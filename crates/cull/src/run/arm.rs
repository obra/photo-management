//! Return pressed before the photo is on screen.

use crate::Key;

/// Holds a Return that was pressed before its photo was on screen at a quality to decide by. The photo landing fires it;
/// any other key, or moving to another photo, takes it back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Arm {
    photo: Option<Key>,
}

/// What a press of Return does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    /// The photo is on screen: carry the commit out now.
    Fire,
    /// Say that the photo will be kept when it is ready, and have it made before anything else.
    Armed,
}

impl Arm {
    /// Return was pressed on a photo that is, or is not yet, on screen at decision quality.
    pub fn press(&mut self, photo: Key, on_screen: bool) -> Press {
        self.photo = (!on_screen).then_some(photo);
        if on_screen { Press::Fire } else { Press::Armed }
    }

    /// A photo is now on screen at decision quality. True when Return was waiting for it: commit now.
    pub fn landed(&mut self, photo: Key) -> bool {
        self.photo == Some(photo) && self.disarm()
    }

    /// Another key was pressed, the photo cannot be shown after all, or the run was left. True when that took a waiting
    /// Return back, which is worth saying.
    pub fn disarm(&mut self) -> bool {
        self.photo.take().is_some()
    }

    /// The photo on the stage is this one now, whatever moved it. True when that took a waiting Return back.
    pub fn staged(&mut self, photo: Option<Key>) -> bool {
        self.photo != photo && self.disarm()
    }

    /// The photo that is being waited for.
    pub fn waiting_for(&self) -> Option<Key> {
        self.photo
    }
}
