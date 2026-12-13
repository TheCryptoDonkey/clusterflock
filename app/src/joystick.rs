//! Opt-in desktop controller input. Wire layout is shared with Joystick's
//! integrations/fray/bridge.mjs. No game state or Fray credentials cross the pipe.
use std::io::Read;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pad {
    pub axes: [i8; 4],
    pub held: u8,
    pub pressed: u8,
    pub released: u8,
    pub connected: bool,
}

#[derive(Default)]
struct Receiver {
    pad: Pad,
    updated: Option<Instant>,
    edge_time: Option<Instant>,
}

impl Receiver {
    fn update(&mut self, frame: [u8; 6], now: Instant) {
        if frame[5] != 1 || frame[..4].contains(&128) {
            self.clear();
            return;
        }
        self.pad.axes = [
            frame[0] as i8,
            frame[1] as i8,
            frame[2] as i8,
            frame[3] as i8,
        ];
        self.expire_edges(now);
        if frame[4] != self.pad.held {
            self.edge_time = Some(now);
        }
        self.pad.pressed |= frame[4] & !self.pad.held;
        self.pad.released |= !frame[4] & self.pad.held;
        self.pad.held = frame[4];
        self.pad.connected = true;
        self.updated = Some(now);
    }

    fn clear(&mut self) {
        *self = Self::default();
    }

    // A tap made in a menu must not fire when gameplay resumes.
    fn expire_edges(&mut self, now: Instant) {
        if self
            .edge_time
            .is_some_and(|t| now.duration_since(t) > Duration::from_millis(350))
        {
            self.pad.pressed = 0;
            self.pad.released = 0;
            self.edge_time = None;
        }
    }

    fn read(&mut self, now: Instant) -> Pad {
        self.expire_edges(now);
        if self
            .updated
            .is_some_and(|t| now.duration_since(t) > Duration::from_millis(350))
        {
            self.clear();
        }
        let value = self.pad;
        self.pad.pressed = 0;
        self.pad.released = 0;
        value
    }
}

static STATE: Mutex<Receiver> = Mutex::new(Receiver {
    pad: Pad {
        axes: [0; 4],
        held: 0,
        pressed: 0,
        released: 0,
        connected: false,
    },
    updated: None,
    edge_time: None,
});

pub fn poll() -> Pad {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    if !*ENABLED.get_or_init(|| {
        if cfg!(target_os = "android")
            || std::env::var_os("JOYSTICK_PIPE").as_deref() != Some("1".as_ref())
        {
            return false;
        }
        std::thread::Builder::new()
            .name("joystick".into())
            .spawn(|| {
                let mut input = std::io::stdin().lock();
                let mut frame = [0u8; 6];
                while input.read_exact(&mut frame).is_ok() {
                    STATE.lock().unwrap().update(frame, Instant::now());
                }
                STATE.lock().unwrap().clear();
            })
            .is_ok()
    }) {
        return Pad::default();
    }
    STATE.lock().unwrap().read(Instant::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_direction_survives_but_old_taps_expire() {
        let mut rx = Receiver::default();
        let t = Instant::now();
        let later = t + Duration::from_millis(400);
        rx.update([50, 0, 0, 0, 1, 1], t);
        rx.update([50, 0, 0, 0, 0, 1], t);
        rx.update([50, 0, 0, 0, 0, 1], later);
        let result = rx.read(later);
        assert_eq!(
            (result.axes[0], result.pressed, result.released),
            (50, 0, 0)
        );
    }

    #[test]
    fn short_taps_disconnect_and_timeout() {
        let mut rx = Receiver::default();
        let t = Instant::now();
        rx.update([127, 129, 0, 0, 1, 1], t);
        rx.update([127, 129, 0, 0, 0, 1], t);
        let tap = rx.read(t);
        assert_eq!((tap.pressed, tap.released, tap.held), (1, 1, 0));
        assert_eq!(rx.read(t).axes, [127, -127, 0, 0]);
        assert_eq!(rx.read(t).pressed, 0);
        assert_eq!(rx.read(t + Duration::from_millis(351)), Pad::default());
        rx.update([1; 6], t);
        rx.update([0; 6], t);
        assert_eq!(rx.read(t), Pad::default());
    }
}
