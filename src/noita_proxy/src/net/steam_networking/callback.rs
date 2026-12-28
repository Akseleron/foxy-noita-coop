//! steamworks 0.11 decodes the SDK bit mask with a single-value match and
//! panics for combined or unknown flags. Keep the platform's exact ABI and
//! make terminal changes win over a simultaneous connection loss.
use steamworks::{Callback, ChatMemberStateChange, LobbyId, SteamId, sys};

#[derive(Debug)]
pub(super) struct MemberUpdate {
    pub lobby: LobbyId,
    pub user_changed: SteamId,
    pub change: ChatMemberStateChange,
}

fn decode(flags: u32) -> ChatMemberStateChange {
    use ChatMemberStateChange::*;
    use sys::EChatMemberStateChange::*;
    if flags & k_EChatMemberStateChangeBanned as u32 != 0 {
        Banned
    } else if flags & k_EChatMemberStateChangeKicked as u32 != 0 {
        Kicked
    } else if flags == k_EChatMemberStateChangeEntered as u32 {
        Entered
    } else if flags == k_EChatMemberStateChangeDisconnected as u32 {
        Disconnected
    } else {
        // Left, ambiguous or unknown. Never infer consent to rejoin.
        Left
    }
}

// SAFETY: this is the same callback id and C record as steamworks 0.11
// LobbyChatUpdate. sys selects the SDK packing for the current platform.
// All fields are fixed-width integers. No reference into Steam is retained.
unsafe impl Callback for MemberUpdate {
    const ID: i32 = <steamworks::LobbyChatUpdate as Callback>::ID;
    const SIZE: i32 = std::mem::size_of::<sys::LobbyChatUpdate_t>() as i32;
    unsafe fn from_raw(raw: *mut std::ffi::c_void) -> Self {
        // SAFETY: manual dispatch provides the callback's readable record.
        let data = unsafe { raw.cast::<sys::LobbyChatUpdate_t>().read_unaligned() };
        Self {
            lobby: LobbyId::from_raw(data.m_ulSteamIDLobby),
            user_changed: SteamId::from_raw(data.m_ulSteamIDUserChanged),
            change: decode(data.m_rgfChatMemberStateChange),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ChatMemberStateChange::*;

    #[test]
    fn sdk_record_preserves_changed_member_even_when_someone_else_made_the_change() {
        assert_eq!(MemberUpdate::ID, 506);
        assert_eq!(
            MemberUpdate::SIZE,
            <steamworks::LobbyChatUpdate as Callback>::SIZE
        );
        let mut storage = [0u8; 1 + MemberUpdate::SIZE as usize];
        let raw = storage[1..].as_mut_ptr();
        let data = sys::LobbyChatUpdate_t {
            m_ulSteamIDLobby: 12,
            m_ulSteamIDUserChanged: 23,
            m_ulSteamIDMakingChange: 50,
            m_rgfChatMemberStateChange: 4 | 8,
        };
        // SAFETY: storage[1..] holds one unaligned, fully initialized record.
        let update = unsafe {
            raw.cast::<sys::LobbyChatUpdate_t>().write_unaligned(data);
            MemberUpdate::from_raw(raw.cast())
        };
        assert_eq!(update.lobby, LobbyId::from_raw(12));
        assert_eq!(update.user_changed, SteamId::from_raw(23));
        assert_eq!(update.change, Kicked);
    }

    #[test]
    fn only_a_pure_involuntary_drop_allows_automatic_recovery() {
        for (f, e) in [
            (1, Entered),
            (2, Left),
            (4, Disconnected),
            (8, Kicked),
            (16, Banned),
            (6, Left),
            (5, Left),
            (15, Kicked),
            (27, Banned),
            (0, Left),
        ] {
            assert_eq!(decode(f), e);
        }
        for f in (0..256).chain([0x80000000, 0x80000004, u32::MAX]) {
            assert_eq!(decode(f) == Disconnected, f == 4);
            assert_eq!(decode(f) == Entered, f == 1);
        }
    }
}

// Some SDK builds deliver a local lobby removal separately from LobbyChatUpdate.
pub(super) struct LobbyKicked {
    lobby: LobbyId,
    reason: u8,
}

impl LobbyKicked {
    pub(super) fn update(self, me: SteamId) -> MemberUpdate {
        MemberUpdate {
            lobby: self.lobby,
            user_changed: me,
            change: if self.reason == 1 {
                ChatMemberStateChange::Disconnected
            } else {
                ChatMemberStateChange::Kicked
            },
        }
    }
}

// SAFETY: use the exact callback constant, layout and packing from the SDK.
// No references into the callback remain after dispatch.
unsafe impl Callback for LobbyKicked {
    const ID: i32 = sys::LobbyKicked_t_k_iCallback as i32;
    const SIZE: i32 = std::mem::size_of::<sys::LobbyKicked_t>() as i32;
    unsafe fn from_raw(raw: *mut std::ffi::c_void) -> Self {
        // SAFETY: the manual dispatcher supplies a LobbyKicked_t record.
        let data = unsafe { raw.cast::<sys::LobbyKicked_t>().read_unaligned() };
        Self {
            lobby: LobbyId::from_raw(data.m_ulSteamIDLobby),
            reason: data.m_bKickedDueToDisconnect,
        }
    }
}

#[test]
fn local_removal_defaults_to_terminal_for_ambiguous_reasons() {
    assert_eq!(LobbyKicked::ID, 512);
    for code in [0, 1, 2, 255] {
        let me = SteamId::from_raw(22);
        let mut raw = sys::LobbyKicked_t {
            m_ulSteamIDLobby: 42,
            m_ulSteamIDAdmin: 99,
            m_bKickedDueToDisconnect: code,
        };
        // SAFETY: aligned, initialized callback record of the declared type.
        let msg = unsafe { LobbyKicked::from_raw(std::ptr::addr_of_mut!(raw).cast()) }.update(me);
        assert_eq!(msg.user_changed, me);
        assert_eq!(msg.lobby, LobbyId::from_raw(42));
        assert_eq!(
            msg.change,
            if code == 1 {
                ChatMemberStateChange::Disconnected
            } else {
                ChatMemberStateChange::Kicked
            }
        );
    }
}
