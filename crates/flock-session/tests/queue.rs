//! Compare actual Cluster Flock snapshots on a constrained downstream.
#![cfg(feature = "native")]

use flock_core::{Command, InputFrame, TICK_HZ};
use flock_session::{net, ClientPhase, ClientSession, HostAuthority, HostConfig};
use fray_netlab::shaper::{Profile, Shaper};
use std::time::{Duration, Instant};

fn measure(queue: usize, cap: u64) {
    let mut cfg = net::net_config(std::env::temp_dir()).lan_only();
    cfg.host_has_player = false;
    cfg.lan_beacon = false;
    cfg.lossy_send_queue_bytes = queue;
    let id = net::test_identity();
    let room = net::host_room(&cfg, &id, "Queue comparison");
    let link = flock_session::door::HostLink::new(room);
    let mut host = HostAuthority::new(Box::new(link.clone()), HostConfig::new(7));
    let (persona, key) = net::own_persona(&id).unwrap();
    host.set_host_identity(Some(persona), Some(key));
    for _ in 0..3 {
        assert!(host.add_bot());
    }

    let start = Instant::now();
    let now = || start.elapsed().as_millis() as u64 + 1;
    let (port, token) = loop {
        host.update(now());
        if let Some(pair) = link.with_lan(|q| Some((q.local_addr()?.port(), q.lan_token()?))) {
            break pair;
        }
        assert!(now() < 10000, "host readiness timeout");
        std::thread::sleep(Duration::from_millis(2));
    };
    let mut profile = Profile::CLEAN;
    profile.up.delay_ms = 20;
    profile.down.delay_ms = 20;
    if cap > 0 {
        profile.down.rate_bytes_per_s = cap;
        profile.down.queue_bytes = 4096;
    }
    let shaper = Shaper::spawn(([127, 0, 0, 1], port).into(), profile, 7).unwrap();
    let transport = net::join_addr(&cfg, &net::test_identity(), shaper.front_addr(), &token);
    let mut client = ClientSession::new(Box::new(transport), "Test", 0);
    let mut ready = false;
    let mut frame = InputFrame::default();
    let mut start_counts = None;
    let mut ages = Vec::new();
    let mut next_sample = 0;
    let mut next_input = 0;
    loop {
        let t = now();
        assert!(t < 40000, "client stalled at {:?}", client.phase());
        host.update(t);
        if *client.phase() == ClientPhase::Running && t >= next_input {
            frame.seq = frame.seq.wrapping_add(1);
            frame.cmd = Some(if frame.seq % 2 == 0 {
                Command::Left
            } else {
                Command::Right
            });
            next_input = t + 1500;
        }
        client.update(t, frame);
        if !ready && *client.phase() == ClientPhase::Lobby {
            client.set_ready(true);
            ready = true;
        }
        if let (Some(world), Some(newest)) = (host.world(), client.newest_host_tick()) {
            if world.tick() >= 120 && newest > 0 {
                let h = host.stats();
                let (at, sent0, got0, starved0) = *start_counts.get_or_insert((
                    t,
                    h.snapshots_sent,
                    client.stats().snapshots,
                    h.starved_ticks,
                ));
                if t >= next_sample {
                    ages.push(world.tick().saturating_sub(u64::from(newest)));
                    next_sample = t + 10;
                }
                if t - at >= 10000 {
                    let sent = h.snapshots_sent - sent0;
                    let got = client.stats().snapshots - got0;
                    assert!(sent > 260 && got > 0 && ages.len() > 650);
                    ages.sort_unstable();
                    let age = |p: usize| {
                        ages[(ages.len() * p).div_ceil(100) - 1] * 1000 / u64::from(TICK_HZ)
                    };
                    println!("queue={queue} cap={cap} delivered={got}/{sent} age_ms_p50={} age_ms_p99={} starved_ticks={} largest_snapshot={}",age(50),age(99),h.starved_ticks-starved0,h.snapshot_bytes_max);
                    break;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    client.leave();
    host.shutdown();
}

#[test]
#[ignore = "real time comparison, run with --ignored --nocapture on an idle host"]
fn compare_snapshot_queues() {
    let default =
        decented_net::NetConfig::new(std::env::temp_dir(), net::APP_TAG).lossy_send_queue_bytes;
    let game = net::net_config(std::env::temp_dir()).lossy_send_queue_bytes;
    for cap in [0, 10000, 5000] {
        for queue in [default, 8448, game, game, 8448, default] {
            measure(queue, cap);
        }
    }
}

#[test]
fn only_the_lossy_queue_is_tuned() {
    let dir = std::env::temp_dir();
    let normal = decented_net::NetConfig::new(&dir, net::APP_TAG);
    let game = net::net_config(&dir);
    assert_eq!(game.lossy_send_queue_bytes, 3072);
    assert_eq!(game.outbound_queue_bytes, normal.outbound_queue_bytes);
    assert_eq!(game.max_reliable_len, normal.max_reliable_len);
    assert_eq!(game.lan_only().lossy_send_queue_bytes, 3072);
}
