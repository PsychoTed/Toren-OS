// SPDX-License-Identifier: MIT OR Apache-2.0
use crate::mixer::{Fate, Mixer, STREAMS};
use crate::protocol::{Volume, rights};
use crate::ring::{BYTES, Broken, ENDED, FRAMES, Frame, RATE, Reader, Writer};
use crate::silent::Silent;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

const PERIOD: u32 = 480;
const FULL: Volume = Volume {
    percent: 100,
    muted: false,
};

/// Zeroed memory for one side, which lives as long as the test program.
fn object() -> *mut u8 {
    Box::leak(vec![0u64; BYTES / 8].into_boxed_slice())
        .as_mut_ptr()
        .cast()
}

fn count(object: *mut u8) -> &'static AtomicU32 {
    // SAFETY: `object` never goes away and is aligned.
    unsafe { AtomicU32::from_ptr(object.cast()) }
}

fn pair() -> (Writer, Reader, [*mut u8; 2]) {
    let [writes, reads] = [object(), object()];
    // SAFETY: both are zeroed, `BYTES` long, and stay.
    let sides = unsafe { (Writer::new(writes, reads), Reader::new(reads, writes)) };
    (sides.0, sides.1, [writes, reads])
}

#[test]
fn sound_survives_the_ring() {
    let (mut writer, mut reader, _) = pair();
    let mut next = (0i16..).map(|n| [n, -n]);
    let mut expected = (0i16..).map(|n| [n, -n]);
    for length in [1, 480, 5000, 3000, 8000] {
        let sound: Vec<Frame> = next.by_ref().take(length).collect();
        assert_eq!(writer.write(&sound), Ok(length));
        assert_eq!(writer.queued(), Ok(length as u32));
        let mut out = vec![[0; 2]; length + 5];
        assert_eq!(reader.read(&mut out), Ok(length));
        assert!(
            out[..length]
                .iter()
                .eq(expected.by_ref().take(length).collect::<Vec<_>>().iter())
        );
        assert_eq!(reader.read(&mut out), Ok(0));
    }
    let more = vec![[7, 7]; FRAMES as usize + 9];
    assert_eq!(writer.write(&more), Ok(FRAMES as usize));
    assert_eq!(writer.write(&more), Ok(0));
}

#[test]
fn impossible_counts_are_found() {
    let (mut writer, mut reader, [writes, reads]) = pair();
    count(writes).store(FRAMES + 1, Relaxed);
    assert_eq!(reader.read(&mut [[0; 2]]), Err(Broken));
    count(reads).store(1, Relaxed);
    assert_eq!(writer.write(&[[0; 2]]), Err(Broken));
}

struct Stage {
    mixer: Mixer,
    volume: Volume,
    streams: [Option<Reader>; STREAMS],
    silent: [bool; STREAMS],
    fates: [Fate; STREAMS],
    out: Writer,
    controller: Reader,
}

impl Stage {
    fn new(volume: Volume) -> Self {
        let (out, controller, _) = pair();
        Self {
            mixer: Mixer::new(volume),
            volume,
            streams: [const { None }; STREAMS],
            silent: [false; STREAMS],
            fates: [Fate::Waits; STREAMS],
            out,
            controller,
        }
    }

    fn play(&mut self, slot: usize, sound: &[Frame]) -> (Writer, *mut u8) {
        let (mut writer, reader, [object, _]) = pair();
        assert_eq!(writer.write(sound), Ok(sound.len()));
        self.streams[slot] = Some(reader);
        (writer, object)
    }

    fn mix(&mut self) -> bool {
        self.fates = [Fate::Waits; STREAMS];
        self.mixer
            .mix(
                (&mut self.streams, &self.silent),
                &mut self.fates,
                self.volume,
                &mut self.out,
                PERIOD,
            )
            .unwrap()
    }

    fn heard(&mut self, length: u32) -> Vec<Frame> {
        let mut out = vec![[0; 2]; length as usize];
        let count = self.controller.read(&mut out).unwrap();
        out.truncate(count);
        out
    }
}

#[test]
fn streams_are_added_and_kept_inside() {
    let mut stage = Stage::new(FULL);
    let _a = stage.play(0, &[[1000, -30000]; 2000]);
    let _b = stage.play(9, &[[234, -30000]; 500]);
    assert!(stage.mix());
    assert_eq!((stage.fates[0], stage.fates[9]), (Fate::Took, Fate::Took));
    assert_eq!(stage.fates[1], Fate::Waits);
    let heard = stage.heard(FRAMES);
    assert_eq!(heard.len(), 960);
    assert!(heard[..500].iter().all(|f| *f == [1234, i16::MIN]));
    // The shorter one is over.
    assert!(heard[500..].iter().all(|f| *f == [1000, -30000]));
}

#[test]
fn a_silent_program_goes_on_unheard() {
    let mut stage = Stage::new(FULL);
    let _a = stage.play(0, &[[100, 100]; 2000]);
    let _b = stage.play(1, &[[7, 7]; 2000]);
    stage.silent[0] = true;
    assert!(stage.mix());
    // It is told that there is room for more, like the other.
    assert_eq!((stage.fates[0], stage.fates[1]), (Fate::Took, Fate::Took));
    assert!(stage.heard(PERIOD).iter().all(|f| *f == [7, 7]));
    assert_eq!(stage.streams[0].as_mut().unwrap().waiting(), Ok(2000 - 960));
    stage.silent[0] = false;
    assert!(stage.mix());
    assert_eq!(stage.heard(FRAMES)[480..], [[107, 107]; 480]);

    // Alone it still has the controller for a clock.
    let mut stage = Stage::new(FULL);
    stage.silent[3] = true;
    let _c = stage.play(3, &[[100, 100]; 2000]);
    assert!(stage.mix());
    assert!(stage.mixer.running());
    assert_eq!(stage.heard(FRAMES), [[0, 0]; 960]);
}

#[test]
fn no_more_than_the_controller_needs_is_mixed() {
    let mut stage = Stage::new(FULL);
    let _a = stage.play(0, &[[1, 1]; 5000]);
    assert!(stage.mix());
    assert!(!stage.mix());
    // Part of a period is not worth it.
    stage.heard(PERIOD - 1);
    assert!(!stage.mix());
    stage.heard(1);
    assert!(stage.mix());
    assert_eq!(stage.out.queued(), Ok(2 * PERIOD));
}

#[test]
fn the_controller_rests_without_sound() {
    let mut stage = Stage::new(FULL);
    assert!(!stage.mix());
    assert!(!stage.mixer.running());
    let _a = stage.play(0, &[[1, 1]; 100]);
    stage.mix();
    let mut periods = 0;
    while stage.mixer.running() {
        stage.heard(PERIOD);
        assert!(stage.mix());
        periods += 1;
    }
    assert!((5 * RATE / PERIOD - 2..5 * RATE / PERIOD + 2).contains(&periods));
    stage.heard(FRAMES);
    assert!(!stage.mix());
}

#[test]
fn a_new_controller_rests_until_there_is_sound() {
    let mut stage = Stage::new(FULL);
    let _a = stage.play(0, &[[1, 1]; 100]);
    stage.mix();
    stage.mixer.stop();
    assert!(!stage.mixer.running());
    stage.heard(FRAMES);
    assert!(!stage.mix());
    let _b = stage.play(1, &[[2, 2]; 100]);
    assert!(stage.mix());
    assert!(stage.mixer.running());
}

#[test]
fn a_stream_ends_after_its_last_sound() {
    let mut stage = Stage::new(FULL);
    let (writer, _) = stage.play(0, &[[1, 1]; 1000]);
    writer.set_flags(ENDED);
    stage.mix();
    assert_eq!(stage.fates[0], Fate::Took);
    stage.heard(FRAMES);
    stage.mix();
    assert_eq!(stage.fates[0], Fate::Took);
    stage.heard(FRAMES);
    stage.mix();
    assert_eq!(stage.fates[0], Fate::Over);
}

#[test]
fn a_program_that_breaks_the_protocol_ends_alone() {
    let mut stage = Stage::new(FULL);
    let _a = stage.play(0, &[[5, 5]; 1000]);
    let (_b, object) = stage.play(1, &[[9, 9]; 1000]);
    count(object).store(FRAMES + 1000, Relaxed);
    stage.mix();
    assert_eq!((stage.fates[0], stage.fates[1]), (Fate::Took, Fate::Over));
    assert!(stage.heard(FRAMES).iter().all(|f| *f == [5, 5]));
}

#[test]
fn the_volume_moves_without_a_step() {
    let mut stage = Stage::new(FULL);
    let _a = stage.play(0, &[[16000, -16000]; 8000]);
    stage.mix();
    stage.heard(FRAMES);
    stage.volume.percent = 50;
    stage.mix();
    let heard = stage.heard(FRAMES);
    assert!(
        heard
            .windows(2)
            .all(|w| (0..=60).contains(&(w[0][0] - w[1][0])))
    );
    assert_eq!(heard[959], [2000, -2000]);
    stage.volume.muted = true;
    stage.mix();
    assert_eq!(stage.heard(FRAMES)[959], [0, 0]);
}

#[test]
fn volumes_and_rights() {
    for volume in [Volume::FIRST, FULL] {
        assert_eq!(Volume::decode(volume.encode()), Some(volume));
    }
    assert_eq!(Volume::decode([101, 0]), None);
    assert_eq!(Volume::decode([1, 2]), None);
    assert!(rights::allows(0, rights::SET_VOLUME));
    assert!(rights::allows(1 << 63 | rights::PLAY, rights::PLAY));
    assert!(!rights::allows(1 << 63 | rights::PLAY, rights::SET_VOLUME));
}

#[test]
fn any_one_program_can_be_silenced_and_not_the_system() {
    use crate::protocol::rights::{PLAY, PLAYER, SET_VOLUME};
    // One that the shell started, and one of Toren's own apps, which the kernel started.
    let (shells, own) = (PLAYER | 1 << 8 | PLAY, 1 << 8 | PLAY);
    let mut silent = Silent::new(0);
    for badge in [shells, own] {
        assert!(!silent.has(badge));
        assert_eq!(silent.set(badge, true), Ok(()));
        assert!(silent.has(badge));
    }
    assert_eq!(silent.set(own, false), Ok(()));
    assert!(silent.has(shells) && !silent.has(own));
    for badge in [0, PLAY, PLAY | SET_VOLUME, PLAYER | PLAY] {
        assert!(silent.set(badge, true).is_err() && !silent.has(badge));
    }
}

#[test]
fn nobody_hears_older_apps_after_the_service_was_started_again_until_it_is_told() {
    use crate::protocol::rights::{PLAY, PLAYER};
    let app = |n: u64| n << 8 | PLAY;
    let mut silent = Silent::new(2);
    assert!(silent.has(app(1)) && silent.has(app(2)) && !silent.has(app(3)));
    assert!(!silent.has(0) && !silent.has(PLAYER | app(1)));
    silent.set(app(1), false).unwrap();
    assert!(!silent.has(app(1)) && silent.has(app(2)));
    silent.set(app(1), true).unwrap();
    assert!(silent.has(app(1)));
}
