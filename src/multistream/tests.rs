use super::*;
use crate::core::output::{NativeOutput, OutputEncoding, OutputProfile, OutputStats};

fn local(port: u16) -> Selection {
    Selection {
        destination: DestinationRef::Local {
            transport: Transport::Rtmp,
            port,
        },
        profile_id: None,
    }
}
fn approved(id: &str) -> Selection {
    Selection {
        destination: DestinationRef::Approved { id: id.into() },
        profile_id: None,
    }
}
fn state() -> State {
    State::load(Path::new("/nonexistent-motive-multistream"))
}
fn native(state: u8, code: i32, frames: u32) -> NativeSlot {
    NativeSlot {
        output: NativeOutput {
            state,
            code,
            active_duration_ms: 0,
            paused: false,
            paused_duration_ms: 0,
            encoding: OutputEncoding::default(),
            stats: OutputStats {
                output_frames: frames,
                output_bytes: u64::from(frames) * 1000,
                ..OutputStats::default()
            },
            diagnostics: None,
        },
        congestion: None,
        video_encoder: Some(1),
        audio_encoder: Some(2),
    }
}
fn begin(member: &mut Member) {
    member.runtime.can_start().unwrap();
    member.runtime.begin(
        OutputKind::Streaming,
        OutputProfile::default(),
        OutputVideo {
            width: 1280,
            height: 720,
            fps: 30,
        },
        None,
    );
}

#[test]
fn selection_is_bounded_unique_and_local_ports_do_not_collide() {
    assert!(validate_selection(&[]).is_ok());
    let four = [local(2001), local(2002), approved("a"), approved("b")];
    assert!(validate_selection(&four).is_ok());
    let mut five = four.to_vec();
    five.push(approved("c"));
    for (selection, code) in [
        (five, "MULTISTREAM_LIMIT"),
        (vec![approved("a"), approved("a")], "DUPLICATE_DESTINATION"),
        (vec![local(2001), local(2001)], "DUPLICATE_DESTINATION"),
        (
            vec![
                local(2001),
                Selection {
                    destination: DestinationRef::Local {
                        transport: Transport::Srt,
                        port: 2001,
                    },
                    profile_id: None,
                },
            ],
            "DUPLICATE_DESTINATION",
        ),
        (vec![local(80)], "INVALID_ENDPOINT"),
        (
            vec![Selection {
                destination: DestinationRef::Local {
                    transport: Transport::Rtmps,
                    port: 2001,
                },
                profile_id: None,
            }],
            "LOCAL_TRANSPORT_UNSUPPORTED",
        ),
    ] {
        let error = validate_selection(&selection).unwrap_err();
        assert_eq!(code_of(&error), code);
    }
}

#[test]
fn changing_the_selection_never_moves_or_drops_a_running_destination() {
    let mut state = state();
    assert_eq!(
        state
            .select(vec![local(2001), local(2002), local(2003)])
            .unwrap(),
        [0, 1, 2]
    );
    begin(&mut state.members[1]);
    state.members[1].observe(native(1, 0, 10), 0);
    // Reordered, one gone, two new: the running one keeps its slot and history.
    let cleared = state
        .select(vec![local(2004), local(2005), local(2002)])
        .unwrap();
    assert_eq!(cleared, [0, 2]);
    let running = &state.members[2];
    assert_eq!(
        (running.key().as_str(), running.slot),
        ("local:rtmp:2002", 1)
    );
    assert_eq!(running.runtime.attempt_id, Some(1));
    let slots: BTreeSet<_> = state.members.iter().map(|m| m.slot).collect();
    assert_eq!(slots.len(), 3);

    let before: Vec<_> = state.members.iter().map(Member::key).collect();
    let mut other_profile = local(2002);
    other_profile.profile_id = Some("low".into());
    for next in [vec![], vec![local(2004)], vec![other_profile]] {
        assert_eq!(code_of(&state.select(next).unwrap_err()), "OUTPUT_BUSY");
        let after: Vec<_> = state.members.iter().map(Member::key).collect();
        assert_eq!(before, after);
    }
}

#[test]
fn one_failure_or_stop_leaves_the_other_destinations_alone() {
    let mut state = state();
    state
        .select(vec![local(2001), local(2002), local(2003)])
        .unwrap();
    for member in &mut state.members {
        begin(member);
        assert!(member.observe(native(1, 0, 30), 0));
    }
    state.members[0].observe(native(0, -5, 40), 1000);
    state.members[1].runtime.request_cancel();
    state.members[1].observe(native(0, 0, 40), 1000);
    state.members[2].observe(native(1, 0, 60), 1000);

    let failed = &state.members[0].runtime;
    assert_eq!(failed.phase, OutputPhase::Error);
    assert_eq!(failed.failure.as_ref().unwrap().code, "OUTPUT_DISCONNECTED");
    // Never restarted by itself: it needs an explicit recovery first.
    assert!(failed.can_start().is_err());
    let stopped = &state.members[1].runtime;
    assert_eq!(stopped.phase, OutputPhase::Idle);
    assert!(stopped.failure.is_none() && stopped.can_start().is_ok());
    assert_eq!(state.members[2].runtime.phase, OutputPhase::Active);
    assert!(state.busy());
}

#[test]
fn an_end_nobody_requested_is_a_failure_even_with_a_clean_code() {
    let mut member = Member::new(local(2001), 0);
    begin(&mut member);
    member.observe(native(1, 0, 30), 0);
    assert!(member.observe(native(0, 0, 60), 1000));
    assert_eq!(
        member.runtime.failure.as_ref().unwrap().code,
        "OUTPUT_ENDED"
    );
    assert_eq!(member.runtime.phase, OutputPhase::Error);
    // Later polls neither clear it nor report it again.
    assert!(!member.observe(native(0, 0, 60), 2000));
    assert!(member.runtime.recovery_required);
    member.runtime.recover().unwrap();
    assert!(member.runtime.can_start().is_ok());
}

#[test]
fn stopping_while_connecting_waits_for_the_connection() {
    let mut member = Member::new(local(2001), 0);
    begin(&mut member);
    member.observe(native(3, 0, 0), 0);
    member.runtime.request_cancel();
    assert!(member.runtime.cancel_deferred);
    assert_eq!(member.runtime.phase, OutputPhase::Connecting);
    member.observe(native(1, 0, 0), 1000);
    assert!(!member.runtime.cancel_deferred);
    assert_eq!(member.runtime.phase, OutputPhase::Stopping);
}

#[test]
fn only_the_declared_upload_speed_is_persisted_and_bad_files_are_reported() {
    let dir = std::env::temp_dir().join(format!("motive-multistream-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(FILE);
    write_private(&path, br#"{"upload_kbps":20000}"#).unwrap();
    let state = State::load(&dir);
    assert_eq!(state.settings.upload_kbps, Some(20000));
    assert!(state.members.is_empty() && state.settings_error.is_none());
    for bad in [
        r#"{"upload_kbps":1}"#,
        r#"{"upload_kbps":9000,"destinations":["a"]}"#,
        "x",
    ] {
        write_private(&path, bad.as_bytes()).unwrap();
        let state = State::load(&dir);
        assert_eq!(state.settings, Settings::default());
        assert_eq!(state.settings_error, Some("MULTISTREAM_SETTINGS_INVALID"));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_command_never_starts_a_group_with_anything_outside() {
    assert!(loopback_only([false, false].into_iter()).is_ok());
    for group in [vec![true], vec![false, true]] {
        let error = loopback_only(group.into_iter()).unwrap_err();
        assert_eq!(code_of(&error), "LOCAL_STREAM_APPROVAL_REQUIRED");
    }
}
