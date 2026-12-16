//! Pure-logic desktop audio mixer intent & routing state (card 45.1).
//!
//! Keeps all policy (which tab is focused, global mute, per-domain stream activity and frame
//! accounting) host-testable so `crates/kernel/src/host_audio.rs` and `crates/dom0-rt` stay thin.
//! No heap allocation, no hardware access.

/// Maximum number of tabs the mixer tracks (matches `dom0-rt` `MAX_TABS`).
pub const AUDIO_MAX_TABS: usize = 4;

/// Audio mixer op codes for `Hc::DomSetDisk(AUDIO_MIX_OP = 14)` (`r10 = flags`):
/// - `op = 0`: query mixer state (writes `AudioMixerStats` to `rdx` GPA if non-zero)
/// - `op = 1`: set mute (`r10 bit 0 = muted`)
/// - `op = 2`: toggle mute
pub const AUDIO_MIX_QUERY: u64 = 0;
pub const AUDIO_MIX_SET_MUTE: u64 = 1;
pub const AUDIO_MIX_TOGGLE_MUTE: u64 = 2;

/// `HostAudioStats::backend` value when no PCI audio controller exists (null sink counter).
pub const AUDIO_BACKEND_NULL: u32 = 0;
/// Intel 82801AA AC97 (`8086:2415`).
pub const AUDIO_BACKEND_AC97: u32 = 1;
/// Intel HDA (`8086:2668`) placeholder backend.
pub const AUDIO_BACKEND_HDA: u32 = 2;

/// Snapshot of the desktop audio mixer state for `dom0` (`AudioMixerStats`, 32 bytes, `#[repr(C)]`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AudioMixerStats {
    /// Focused domain receiving host audio (or `FOCUS_NONE = 0xFFFF_FFFF`).
    pub focused_dom: u32,
    /// `1` when the global mixer is muted (all taps silenced, background discarded).
    pub muted: u32,
    /// Number of tabs being tracked by the mixer.
    pub active_tabs: u32,
    /// `1` when the focused domain has a running `virtio-snd` stream.
    pub stream_active: u32,
    /// Total S16_LE stereo 48 kHz frames delivered to the host sink (focused, unmuted).
    pub frames_played: u64,
    /// Total bytes discarded from background or muted tabs.
    pub muted_bytes: u64,
}

/// `FOCUS_NONE` sentinel used by `hv-abi` (`0xFFFF_FFFF`).
pub const FOCUS_NONE: u32 = 0xFFFF_FFFF;

/// Per-domain tab audio state tracked by the mixer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TabAudio {
    pub dom_id: u32,
    /// True while the tab's `virtio-snd` stream is in `Running` state.
    pub running: bool,
    /// True when `virtio_audio` has attached (`SND_ATTACH`).
    pub attached: bool,
    /// Cumulative frames submitted by this tab (all streams, even muted).
    pub frames_tx: u64,
}

/// Destination for a tab's PCM samples for the current mixer tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// Focused and unmuted: deliver to the host sink.
    Host,
    /// Background tab or global mute: discard (counted in `muted_bytes`).
    Muted,
}

/// Mutable mixer routing state (pure, host-testable).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mixer {
    pub muted: bool,
    pub focused_dom: u32,
    pub tabs: [Option<TabAudio>; AUDIO_MAX_TABS],
    pub frames_played: u64,
    pub muted_bytes: u64,
    pub focused_bytes: u64,
}

impl Mixer {
    pub const fn new() -> Self {
        Self {
            muted: false,
            focused_dom: FOCUS_NONE,
            tabs: [None; AUDIO_MAX_TABS],
            frames_played: 0,
            muted_bytes: 0,
            focused_bytes: 0,
        }
    }

    /// Register or update a tab's audio state. Returns true if the tab was newly registered.
    pub fn upsert_tab(&mut self, dom_id: u32, attached: bool, running: bool) -> bool {
        for slot in self.tabs.iter_mut() {
            if let Some(t) = slot
                && t.dom_id == dom_id
            {
                t.attached = attached;
                t.running = running;
                return false;
            }
        }
        for slot in self.tabs.iter_mut() {
            if slot.is_none() {
                *slot = Some(TabAudio {
                    dom_id,
                    running,
                    attached,
                    frames_tx: 0,
                });
                return true;
            }
        }
        // Table full: replace the oldest non-focused entry.
        let idx = self
            .tabs
            .iter()
            .position(|t| t.as_ref().is_some_and(|t| t.dom_id != self.focused_dom))
            .unwrap_or(0);
        self.tabs[idx] = Some(TabAudio {
            dom_id,
            running,
            attached,
            frames_tx: 0,
        });
        true
    }

    /// True if the tab with `dom_id` is currently attached and its stream is running.
    pub fn is_stream_active(&self, dom_id: u32) -> bool {
        self.tabs
            .iter()
            .flatten()
            .any(|t| t.dom_id == dom_id && t.attached && t.running)
    }

    /// Route decision for a tab given the current focus and global mute state.
    pub fn route_for(&self, dom_id: u32) -> Route {
        if self.muted || dom_id != self.focused_dom {
            Route::Muted
        } else {
            Route::Host
        }
    }

    /// Account for `frames` (S16_LE stereo) submitted by `dom_id` for one pump tick.
    /// Returns the number of frames delivered to the host sink (0 for muted/background tabs).
    pub fn submit(&mut self, dom_id: u32, frames: u32, bytes: u32) -> u32 {
        if let Some(t) = self.tabs.iter_mut().flatten().find(|t| t.dom_id == dom_id) {
            t.frames_tx = t.frames_tx.saturating_add(u64::from(frames));
        }
        match self.route_for(dom_id) {
            Route::Host => {
                self.focused_bytes = self.focused_bytes.saturating_add(u64::from(bytes));
                self.frames_played = self.frames_played.saturating_add(u64::from(frames));
                frames
            }
            Route::Muted => {
                self.muted_bytes = self.muted_bytes.saturating_add(u64::from(bytes));
                0
            }
        }
    }

    /// Total number of registered tabs.
    pub fn active_tabs(&self) -> u32 {
        self.tabs.iter().filter(|t| t.is_some()).count() as u32
    }

    /// Whether the focused domain has an active (running) stream.
    pub fn focused_stream_active(&self) -> bool {
        !self.muted && self.is_stream_active(self.focused_dom)
    }

    /// Snapshot for `dom0` / gates.
    pub fn stats(&self) -> AudioMixerStats {
        AudioMixerStats {
            focused_dom: self.focused_dom,
            muted: u32::from(self.muted),
            active_tabs: self.active_tabs(),
            stream_active: u32::from(self.focused_stream_active()),
            frames_played: self.frames_played,
            muted_bytes: self.muted_bytes,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_host_only_for_focused_and_unmuted() {
        let mut m = Mixer::new();
        m.upsert_tab(1, true, true);
        m.upsert_tab(2, true, true);
        m.focused_dom = 1;
        assert_eq!(m.route_for(1), Route::Host);
        assert_eq!(m.route_for(2), Route::Muted);
        // Switch focus to tab 2: tab 1 becomes muted immediately.
        m.focused_dom = 2;
        assert_eq!(m.route_for(1), Route::Muted);
        assert_eq!(m.route_for(2), Route::Host);
        // Global mute silences everything including the focused tab.
        m.muted = true;
        assert_eq!(m.route_for(2), Route::Muted);
        m.muted = false;
        assert_eq!(m.route_for(2), Route::Host);
    }

    #[test]
    fn submit_counts_frames_and_muted_bytes() {
        let mut m = Mixer::new();
        m.upsert_tab(1, true, true);
        m.upsert_tab(2, true, true);
        m.focused_dom = 1;
        assert_eq!(m.submit(1, 1024, 4096), 1024);
        assert_eq!(m.submit(2, 512, 2048), 0);
        assert_eq!(m.frames_played, 1024);
        assert_eq!(m.focused_bytes, 4096);
        assert_eq!(m.muted_bytes, 2048);
        // Mute focused tab: frames played stop, muted bytes grow.
        m.muted = true;
        assert_eq!(m.submit(1, 1024, 4096), 0);
        assert_eq!(m.frames_played, 1024);
        assert_eq!(m.muted_bytes, 2048 + 4096);
    }

    #[test]
    fn upsert_updates_running_and_prunes_overflow() {
        let mut m = Mixer::new();
        assert!(m.upsert_tab(1, true, false));
        assert!(!m.upsert_tab(1, true, true));
        assert!(m.is_stream_active(1));
        assert!(!m.is_stream_active(2));
        for id in 2..=6 {
            m.upsert_tab(id, true, true);
        }
        assert!(m.active_tabs() <= AUDIO_MAX_TABS as u32);
        assert_eq!(m.active_tabs(), AUDIO_MAX_TABS as u32);
    }

    #[test]
    fn focused_stream_active_respects_mute_and_running() {
        let mut m = Mixer::new();
        m.upsert_tab(7, true, true);
        m.focused_dom = 7;
        assert!(m.focused_stream_active());
        m.muted = true;
        assert!(!m.focused_stream_active());
        m.muted = false;
        m.upsert_tab(7, true, false);
        assert!(!m.focused_stream_active());
    }

    #[test]
    fn stats_layout_and_values() {
        assert_eq!(core::mem::size_of::<AudioMixerStats>(), 32);
        assert_eq!(core::mem::align_of::<AudioMixerStats>(), 8);
        let mut m = Mixer::new();
        m.upsert_tab(3, true, true);
        m.focused_dom = 3;
        let _ = m.submit(3, 480, 1920);
        let s = m.stats();
        assert_eq!(s.focused_dom, 3);
        assert_eq!(s.muted, 0);
        assert_eq!(s.active_tabs, 1);
        assert_eq!(s.stream_active, 1);
        assert_eq!(s.frames_played, 480);
        assert_eq!(s.muted_bytes, 0);
    }
}
