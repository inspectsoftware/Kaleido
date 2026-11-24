//! Recording that starts and stops by itself: for a game, or for a program the
//! user has listed. The decision is plain logic; the background thread feeds it
//! what is in front once a second.
use kaleido_engine::Foreground;

/// Programs that fill the screen without being games: browsers and players
/// showing a film. Compared with the program's file name, in small letters.
const NOT_GAMES: [&str; 14] = ["chrome", "msedge", "firefox", "opera", "brave", "vivaldi", "iexplore", "vlc", "mpc-hc", "mpc-hc64", "mpv", "wmplayer", "powerpnt", "applicationframehost"];

#[derive(Default)]
pub struct Auto {
    /// The process an automatic recording was started for.
    started_for: Option<u32>,
}

impl Auto {
    pub fn active(&self) -> bool {
        self.started_for.is_some()
    }

    /// What to do about recording now: `Some(true)` to start, `Some(false)` to
    /// stop, `None` to leave things as they are.
    ///
    /// `mode` is 0 for off, 1 for games (a program that fills its display and is
    /// not a browser or a player), 2 for the programs in `listed`. A recording
    /// started here ends when its program does, not when the user looks away
    /// from it, and turning the setting off does not cut it short. One the user
    /// started is never touched, and one the user stopped is not started again
    /// while the same program stays in front.
    pub fn step(&mut self, mode: usize, listed: &[String], front: Option<&Foreground>, recording: bool, running: impl Fn(u32) -> bool) -> Option<bool> {
        if let Some(pid) = self.started_for {
            if recording {
                // Ours, and still going: it ends when its program does.
                if running(pid) {
                    return None;
                }
                self.started_for = None;
                return Some(false);
            }
            // The user stopped it: it is not started again while that program stays in front.
            if front.is_some_and(|front| front.pid == pid) {
                return None;
            }
            self.started_for = None;
        }
        let front = front.filter(|_| !recording)?;
        let wanted = match mode {
            1 => front.fullscreen && !NOT_GAMES.contains(&front.program.as_str()),
            2 => listed.iter().any(|program| program.eq_ignore_ascii_case(&front.program)),
            _ => false,
        };
        wanted.then(|| {
            self.started_for = Some(front.pid);
            true
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn front(program: &str, pid: u32, fullscreen: bool) -> Foreground {
        Foreground { name: program.to_owned(), program: program.to_owned(), pid, fullscreen }
    }

    #[test]
    fn a_game_is_recorded_until_it_ends() {
        let mut auto = Auto::default();
        let game = front("starfall", 10, true);
        assert_eq!(auto.step(1, &[], Some(&front("notepad", 3, false)), false, |_| true), None, "a window is not a game");
        assert_eq!(auto.step(1, &[], Some(&front("chrome", 4, true)), false, |_| true), None, "a browser showing a film is not a game");
        assert_eq!(auto.step(0, &[], Some(&game), false, |_| true), None, "off is off");
        assert_eq!(auto.step(1, &[], Some(&game), false, |_| true), Some(true));
        // Recording now. Looking at another window changes nothing.
        assert_eq!(auto.step(1, &[], Some(&front("discord", 5, false)), true, |_| true), None);
        assert_eq!(auto.step(1, &[], Some(&game), true, |_| true), None);
        // The game ends: so does the recording.
        assert_eq!(auto.step(1, &[], None, true, |pid| pid != 10), Some(false));
        assert_eq!(auto.step(1, &[], None, false, |_| true), None);
    }

    #[test]
    fn the_users_own_choices_are_left_alone() {
        let mut auto = Auto::default();
        let game = front("starfall", 10, true);
        // A recording the user started is not ours to stop, whatever ends.
        assert_eq!(auto.step(1, &[], Some(&game), true, |_| false), None);
        // The user stops an automatic recording: it does not start again for that game.
        let mut auto = Auto::default();
        assert_eq!(auto.step(1, &[], Some(&game), false, |_| true), Some(true));
        assert_eq!(auto.step(1, &[], Some(&game), false, |_| true), None);
        assert_eq!(auto.step(1, &[], Some(&game), false, |_| true), None);
        // Until another program has been in front.
        assert_eq!(auto.step(1, &[], Some(&front("notepad", 3, false)), false, |_| true), None);
        assert_eq!(auto.step(1, &[], Some(&game), false, |_| true), Some(true));
    }

    #[test]
    fn a_listed_program_is_recorded_whatever_its_size() {
        let mut auto = Auto::default();
        let listed = ["blender".to_owned()];
        assert_eq!(auto.step(2, &listed, Some(&front("starfall", 10, true)), false, |_| true), None, "games are not recorded in this mode");
        assert_eq!(auto.step(2, &listed, Some(&front("blender", 11, false)), false, |_| true), Some(true));
        assert_eq!(auto.step(2, &listed, None, true, |_| false), Some(false));
    }
}
