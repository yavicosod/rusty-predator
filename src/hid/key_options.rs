//! Settings the per-key USB keyboards hold themselves: the Windows key lock and the 30 s backlight
//! timeout. Commands from PredatorSense 3 (`PSAdminAgent.exe`) and PredatorSense 5, matching
//! OpenSense and openhelios. Each one is offered only when its read answers; writes need
//! `Settings::experimental`.

use super::{bus, command, darfon, keyboard, run, Info, Io, Step};
use crate::controller::{Error, Result};
use std::time::Duration;

const WIN_LOCK: u8 = 0x03;
const WIN_LOCK_GET: u8 = 0x83;
const TIMEOUT: u8 = 0x30;
const TIMEOUT_GET: u8 = 0xB0;

/// The keyboard's own settings; `None` = it doesn't answer for that one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyOptions {
    path: String,
    /// Windows and Menu keys locked.
    pub win_lock: Option<bool>,
    /// Backlight off after 30 s without a key press (else never).
    pub timeout_30s: Option<bool>,
}

/// Whether `info` is the command collection of a keyboard with these settings.
fn has_options(info: &Info) -> bool {
    // Darfon keyboards whose lighting Rusty Predator doesn't drive have them too.
    let darfon = info.vid == darfon::VID && matches!(info.pid, 0x7CB0 | 0x7CB1 | 0x9CBA | 0x9CBB | 0x0B9D..=0x0BA0);
    info.usage_page >= 0xFF00
        && info.feature_len == 9
        && (darfon || keyboard::Model::from_ids(info.vid, info.pid).is_some())
}

/// Ask with command `get`: the 9-byte answer, report ID first.
fn ask(io: &dyn Io, get: u8) -> Result<[u8; 9]> {
    io.set_feature(&command(&[get]))?;
    std::thread::sleep(Duration::from_millis(20));
    let mut r = [0u8; 9];
    io.get_feature(&mut r)?;
    Ok(r)
}

/// The Windows key lock: byte 2, 0 or 3.
fn read_win_lock(io: &dyn Io) -> Option<bool> {
    let r = ask(io, WIN_LOCK_GET).ok()?;
    matches!(r[2], 0..=3).then_some(r[2] & 1 != 0)
}

/// The timeout (byte 3, 0 or 1) and the MagForce replace mode (byte 4), which a write must keep.
fn read_timeout(io: &dyn Io) -> Option<(bool, u8)> {
    let r = ask(io, TIMEOUT_GET).ok()?;
    matches!(r[3], 0 | 1).then_some((r[3] == 1, r[4]))
}

fn win_lock_step(locked: bool) -> Step {
    Step::Feature(command(&[WIN_LOCK, if locked { 3 } else { 0 }]))
}

fn timeout_step(on: bool, replace_mode: u8) -> Step {
    Step::Feature(command(&[TIMEOUT, 0x01, u8::from(on), replace_mode]))
}

impl KeyOptions {
    /// Lock or free the Windows and Menu keys.
    ///
    /// # Errors
    /// `Error::NotPresent` when the keyboard has no lock, `Error::Os` from the device.
    pub fn set_win_lock(&mut self, locked: bool) -> Result<()> {
        self.win_lock.ok_or(Error::NotPresent("The Windows key lock"))?;
        run(&bus::Device::open(&self.path)?, &[win_lock_step(locked)])?;
        self.win_lock = Some(locked);
        Ok(())
    }

    /// Switch the backlight off after 30 s (`on`) or never.
    ///
    /// # Errors
    /// `Error::NotPresent` when the keyboard has no timeout, `Error::Os` from the device.
    pub fn set_timeout_30s(&mut self, on: bool) -> Result<()> {
        self.timeout_30s.ok_or(Error::NotPresent("Backlight timeout"))?;
        let device = bus::Device::open(&self.path)?;
        let (_, replace_mode) =
            read_timeout(&device).ok_or_else(|| Error::Os("the keyboard's backlight timeout can't be read".into()))?;
        run(&device, &[timeout_step(on, replace_mode)])?;
        self.timeout_30s = Some(on);
        Ok(())
    }
}

/// The settings of this laptop's USB keyboard, if it has any. Changes nothing.
#[must_use]
pub fn detect() -> Option<KeyOptions> {
    bus::list().into_iter().filter(has_options).find_map(|info| {
        let device = bus::Device::open(&info.path).ok()?;
        let win_lock = read_win_lock(&device);
        let timeout_30s = read_timeout(&device).map(|(on, _)| on);
        (win_lock.is_some() || timeout_30s.is_some()).then_some(KeyOptions { path: info.path, win_lock, timeout_30s })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hid::test_io::Recorder;

    #[test]
    fn commands_and_answers() {
        assert_eq!(win_lock_step(true), Step::Feature(vec![0, 3, 3, 0, 0, 0, 0, 0, 0xF9]));
        assert_eq!(win_lock_step(false), Step::Feature(command(&[3, 0])));
        assert_eq!(timeout_step(true, 1), Step::Feature(command(&[0x30, 1, 1, 1])));
        let io = Recorder { feature_reply: vec![0, 0xB0, 3, 1, 1, 0, 0, 0, 0].into(), ..Recorder::default() };
        assert_eq!((read_win_lock(&io), read_timeout(&io)), (Some(true), Some((true, 1))));
        assert_eq!(*io.sent.borrow(), [Step::Feature(command(&[0x83])), Step::Feature(command(&[0xB0]))]);
        io.feature_reply.replace(vec![0xFF; 9]);
        assert_eq!((read_win_lock(&io), read_timeout(&io)), (None, None));
    }

    #[test]
    fn only_the_command_collection_counts() {
        let info = |vid, pid, usage_page, feature_len| Info {
            path: String::new(),
            vid,
            pid,
            usage_page,
            usage: 1,
            feature_len,
            output_len: 65,
        };
        for (vid, pid, page) in [(0x04F2, 0x0117, 0xFF02), (0x05AF, 0x668A, 0xFF02), (0x0D62, 0x7CB0, 0xFF01)] {
            assert!(has_options(&info(vid, pid, page, 9)), "{vid:04X}:{pid:04X}");
            assert!(!has_options(&info(vid, pid, page, 0)) && !has_options(&info(vid, pid, 1, 9)));
        }
        assert!(!has_options(&info(0x0D62, 0xBA51, 0xFF01, 9)), "the cover logo");
    }
}
