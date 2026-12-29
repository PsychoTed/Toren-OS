// SPDX-License-Identifier: MIT OR Apache-2.0
//! The server beside the real one, which gets the same requests and has to give the same answers, and with real programs.

#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

use super::*;
use format::{Format, Spec};
use proptest::prelude::*;
use std::f64::consts::PI;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Where the servers of this test process are.
fn folder() -> PathBuf {
    let folder = std::env::temp_dir().join(format!("toren-pulse-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

/// Frames that are mixed at a time, and how many the loudspeakers are behind.
const PERIOD: usize = 480;
const BEHIND: usize = 1920;

/// This server, at a path, until the test process ends. With everything that it played, from the first sound on.
fn ours(test: &str) -> (PathBuf, Arc<Mutex<Vec<Frame>>>) {
    let path = folder().join(test);
    let listener = UnixListener::bind(&path).unwrap();
    listener.set_nonblocking(true).unwrap();
    let played = Arc::new(Mutex::new(Vec::new()));
    let copy = played.clone();
    std::thread::spawn(move || serve(&listener, &copy));
    (path, played)
}

fn serve(listener: &UnixListener, played: &Mutex<Vec<Frame>>) {
    let mut sound = Sound::new();
    let mut programs: Vec<(Program, UnixStream)> = Vec::new();
    // Frames mixed since then.
    let mut since: Option<(Instant, usize)> = None;
    loop {
        if let Ok((stream, _)) = listener.accept() {
            stream.set_nonblocking(true).unwrap();
            programs.push((sound.connect(std::process::id()), stream));
        }
        let frames = |begin: Instant| (begin.elapsed().as_secs_f64() * f64::from(RATE)) as usize;
        match &mut since {
            None => sound.set_delay(BEHIND),
            Some((begin, mixed)) => {
                while *mixed < frames(*begin) + BEHIND {
                    sound.set_delay((*mixed).saturating_sub(frames(*begin)));
                    let mut out = [[0; 2]; PERIOD];
                    sound.mix(&mut out);
                    played.lock().unwrap().extend(out);
                    *mixed += PERIOD;
                }
                sound.set_delay(mixed.saturating_sub(frames(*begin)));
            }
        }
        let mut gone = Vec::new();
        for (program, stream) in &mut programs {
            let mut data = [0; 10_000];
            match stream.read(&mut data) {
                Ok(0) => gone.push(*program),
                Ok(len) => sound.receive(*program, &data[..len]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                Err(_) => gone.push(*program),
            }
        }
        for (program, stream) in &mut programs {
            if let Ok(len) = stream.write(sound.output(*program)) {
                sound.sent(*program, len);
            }
            if sound.has_ended(*program) {
                gone.push(*program);
            }
        }
        programs.retain(|(program, _)| !gone.contains(program));
        gone.dedup();
        gone.into_iter()
            .for_each(|program| sound.disconnect(program));
        if !sound.is_active() {
            since = None;
        } else if since.is_none() {
            // Silence comes first, so that programs are not asked for much at once.
            since = Some((Instant::now(), BEHIND));
        }
        std::thread::sleep(Duration::from_micros(200));
    }
}

/// A program that speaks the protocol itself.
struct Talk {
    stream: UnixStream,
    input: Vec<u8>,
    number: u32,
}

/// A message: of a command and the request that it answers, with the values after them.
#[derive(Clone, Debug, PartialEq)]
struct Told(u32, u32, Vec<u8>);

impl Told {
    /// The kinds of the values, without what they are.
    fn kinds(&self) -> String {
        let mut rest = &self.2[..];
        let mut kinds = String::new();
        while let Some((kind, after)) = rest.split_first() {
            kinds.push(if *kind == b'1' {
                '0'
            } else {
                char::from(*kind)
            });
            let mut reader = Reader(rest);
            rest = match kind {
                b'L' | b'V' => &after[4..],
                b'B' => &after[1..],
                b'0' | b'1' | b'N' => after,
                b'R' | b'r' | b'U' | b'T' => &after[8..],
                b't' => reader.text().map(|_| reader.0).unwrap(),
                b'a' => &after[6..],
                b'm' => &after[1 + usize::from(after[0])..],
                b'v' => &after[1 + 4 * usize::from(after[0])..],
                b'P' => reader.properties().map(|_| reader.0).unwrap(),
                b'f' => reader.format().map(|_| reader.0).unwrap(),
                _ => panic!("{kind} {:?} {kinds}", self.2),
            };
        }
        kinds
    }
}

fn message(channel: u32, seek: u32, offset: i64, content: &[u8]) -> Vec<u8> {
    let mut all = Vec::new();
    all.extend((content.len() as u32).to_be_bytes());
    all.extend(channel.to_be_bytes());
    all.extend(offset.to_be_bytes());
    all.extend(seek.to_be_bytes());
    all.extend(content);
    all
}

fn request(command: u32, number: u32, write: impl FnOnce(&mut Writer)) -> Vec<u8> {
    let mut to = Writer::default();
    to.u32(command);
    to.u32(number);
    write(&mut to);
    message(COMMAND, 0, 0, &to.0)
}

/// Take the first message from what came.
fn next(input: &mut Vec<u8>) -> Option<Told> {
    let len = u32::from_be_bytes(*input.first_chunk()?) as usize;
    let content = input.get(HEADER..HEADER + len)?.to_vec();
    input.drain(..HEADER + len);
    let mut reader = Reader(&content);
    let (command, number) = (reader.u32().unwrap(), reader.u32().unwrap());
    Some(Told(command, number, reader.0.to_vec()))
}

fn greet(to: &mut Writer) {
    to.u32(35);
    to.0.extend(b"x\0\0\x01\0");
    to.0.extend([0; 256]);
}

/// What a program asks for with a new stream.
#[derive(Clone)]
struct Wanted {
    spec: Spec,
    map: Map,
    buffering: [u32; 4],
    volume: Option<u32>,
    format: Option<Properties>,
}

impl Wanted {
    fn new(format: u8, channels: u8, rate: u32) -> Wanted {
        Wanted {
            spec: Spec {
                format: Format(format),
                channels,
                rate,
            },
            map: Map::usual(channels),
            buffering: [u32::MAX; 4],
            volume: None,
            format: None,
        }
    }

    fn write(&self, to: &mut Writer) {
        let [most, target, start, least] = self.buffering;
        to.spec(&self.spec);
        to.map(&self.map);
        to.u32(NOTHING);
        to.no_text();
        to.u32(most);
        to.bool(false);
        to.u32(target);
        to.u32(start);
        to.u32(least);
        to.u32(0);
        let channels = usize::from(self.spec.channels.max(1));
        to.volume(&vec![self.volume.unwrap_or(NORMAL); channels]);
        (0..9).for_each(|_| to.bool(false));
        to.properties(&vec![(MEDIA_NAME.to_vec(), b"test\0".to_vec())]);
        to.bool(self.volume.is_some());
        (0..6).for_each(|_| to.bool(false));
        to.u8(self.format.is_some().into());
        if let Some(format) = &self.format {
            to.format(format);
        }
    }
}

impl Talk {
    fn new(path: &Path) -> Talk {
        let stream = UnixStream::connect(path).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut talk = Talk {
            stream,
            input: Vec::new(),
            number: 0,
        };
        talk.ask(AUTH, greet);
        talk.ask(SET_NAME, |to| to.properties(&Properties::new()));
        talk
    }

    fn hear(&mut self) -> Told {
        loop {
            if let Some(told) = next(&mut self.input) {
                return told;
            }
            let mut data = [0; 10_000];
            let len = self.stream.read(&mut data).unwrap();
            assert!(len > 0, "the connection ended");
            self.input.extend(&data[..len]);
        }
    }

    /// The answer. What comes before it is dropped.
    fn ask(&mut self, command: u32, write: impl FnOnce(&mut Writer)) -> Told {
        self.number += 1;
        let request = request(command, self.number, write);
        self.stream.write_all(&request).unwrap();
        loop {
            let told = self.hear();
            if told.1 == self.number {
                return told;
            }
        }
    }
}

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// PulseAudio, with one place to play to, which nobody hears.
fn theirs() -> (Server, PathBuf) {
    let folder = folder().join("real");
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("socket");
    let mut command = Command::new("pulseaudio");
    command
        .args([
            "-n",
            "--daemonize=no",
            "--exit-idle-time=-1",
            "--use-pid-file=no",
        ])
        .args(["-L", "module-null-sink sink_name=toren rate=48000", "-L"])
        .arg(format!(
            "module-native-protocol-unix auth-anonymous=1 socket={}",
            path.display()
        ))
        .stderr(Stdio::null());
    for name in ["HOME", "XDG_RUNTIME_DIR", "XDG_CONFIG_HOME"] {
        command.env(name, &folder);
    }
    let server = Server(command.spawn().expect("Ubuntu's package pulseaudio"));
    let begin = Instant::now();
    while UnixStream::connect(&path).is_err() {
        assert!(begin.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(20));
    }
    (server, path)
}

/// The answers to one request, ours and theirs.
fn both([ours, theirs]: &mut [Talk; 2], command: u32, write: impl Fn(&mut Writer)) -> [Told; 2] {
    [ours.ask(command, &write), theirs.ask(command, &write)]
}

#[test]
fn answers_as_the_real_server() {
    let (_server, real) = theirs();
    let mut talks = [ours("answers").0, real].map(|path| Talk::new(&path));
    let same = |talks: &mut [Talk; 2], command, write: &dyn Fn(&mut Writer)| {
        let [ours, theirs] = both(talks, command, write);
        assert_eq!(ours, theirs, "{command}");
    };
    let alike = |talks: &mut [Talk; 2], command, write: &dyn Fn(&mut Writer)| {
        let [ours, theirs] = both(talks, command, write);
        assert_eq!(ours.0, theirs.0, "{command}");
        // Ours has no monitor to record from, no module, and no default source.
        let free = |kinds: String| kinds.replace('N', "t");
        assert_eq!(free(ours.kinds()), free(theirs.kinds()), "{command}");
    };
    let nothing: &dyn Fn(&mut Writer) = &|_| {};
    let number = |number| move |to: &mut Writer| to.u32(number);
    let sink = |name: &'static [u8]| {
        move |to: &mut Writer| {
            to.u32(NOTHING);
            to.text(name);
        }
    };
    for command in [SERVER, SINKS, STATISTICS] {
        alike(&mut talks, command, nothing);
    }
    for command in [STREAMS, RECORDINGS, SAMPLES, CARDS] {
        same(&mut talks, command, nothing);
    }
    alike(&mut talks, SINK_INFO, &sink(SINK_NAME));
    alike(&mut talks, SINK_INFO, &sink(DEFAULT_SINK));
    same(&mut talks, SINK_INFO, &sink(b"other"));
    same(&mut talks, LOOK_UP_SINK, &|to| to.text(SINK_NAME));
    same(&mut talks, LOOK_UP_SINK, &|to| to.text(b"other"));
    // The number of each program itself.
    alike(&mut talks, CLIENT, &number(1));
    for command in [STREAM_INFO, CLIENT] {
        same(&mut talks, command, &number(1000));
    }
    for command in [DELETE_STREAM, DRAIN, FLUSH, TRIGGER, FILL] {
        same(&mut talks, command, &number(1000));
    }
    same(&mut talks, SUBSCRIBE, &number(0));

    // What becomes of what a program wishes. The delay at the end is another one.
    let buffer = |target, start, least| [u32::MAX, target, start, least];
    let text = |name: &[u8], value: &[u8]| (name.to_vec(), [value, b"\0"].concat());
    let packed = vec![
        text(b"format.sample_format", b"\"float32le\""),
        text(b"format.rate", b"44100"),
        text(b"format.channels", b"2"),
        text(b"format.channel_map", b"\"front-left,front-right\""),
    ];
    let mut wishes = Vec::new();
    for (format, channels, rate) in [
        (3, 2, 44_100),
        (5, 6, 48_000),
        (0, 1, 8_000),
        (9, 2, 96_000),
    ] {
        for buffering in [
            [u32::MAX; 4],
            buffer(96_000, u32::MAX, u32::MAX),
            buffer(96_000, 0, 9_600),
            buffer(48_000, 4_800, 7_200),
        ] {
            wishes.push(Wanted {
                buffering,
                ..Wanted::new(format, channels, rate)
            });
        }
    }
    wishes.push(Wanted {
        format: Some(packed),
        spec: Spec {
            format: Format(255),
            channels: 0,
            rate: 0,
        },
        map: Map(Vec::new()),
        ..Wanted::new(3, 2, 48_000)
    });
    for (channel, wanted) in (0..).zip(&wishes) {
        let [ours, theirs] = both(&mut talks, CREATE_STREAM, |to| wanted.write(to));
        assert_eq!((ours.0, ours.kinds()), (theirs.0, theirs.kinds()));
        let values = |told: &Told| {
            let mut from = Reader(&told.2);
            let channel = from.u32().unwrap();
            from.u32().unwrap();
            let asked = from.u32().unwrap();
            let buffering = buffering(&mut from).unwrap();
            let (spec, map) = (from.spec().unwrap(), from.map().unwrap());
            let sink = (from.u32().unwrap(), from.text().unwrap().unwrap().to_vec());
            let is_suspended = from.bool().unwrap();
            // A letter and 8 bytes.
            from.0 = &from.0[9..];
            let (encoding, mut about) = from.format().unwrap();
            about.sort();
            (
                (channel, asked, buffering, spec),
                (map, sink, is_suspended, encoding, about),
            )
        };
        assert_eq!(values(&ours), values(&theirs), "{:?}", wanted.spec);
        same(&mut talks, DRAIN, &number(channel));
        same(&mut talks, CORK, &|to| {
            to.u32(channel);
            to.bool(true);
        });
        same(&mut talks, SET_RATE, &|to| {
            to.u32(channel);
            to.u32(0);
        });
        alike(&mut talks, LATENCY, &|to| {
            to.u32(channel);
            to.time([5, 6]);
        });
        alike(&mut talks, STREAMS, nothing);
        same(&mut talks, DELETE_STREAM, &number(channel));
    }
}

/// A program without a connection, so that a test says when time goes on.
struct Direct {
    sound: Sound,
    program: Program,
    input: Vec<u8>,
    number: u32,
}

impl Direct {
    fn new() -> Direct {
        let mut sound = Sound::new();
        let program = sound.connect(1);
        let mut direct = Direct {
            sound,
            program,
            input: Vec::new(),
            number: 0,
        };
        let greeting = direct.ask(AUTH, |to| {
            // It knows all kinds of shared memory, and is not offered any.
            to.u32(0xc000_0000 | 35);
            to.0.extend(b"x\0\0\0\0");
        });
        assert_eq!(Reader(&greeting.2).u32(), Some(VERSION));
        direct.ask(SET_NAME, |to| to.properties(&Properties::new()));
        direct
    }

    fn told(&mut self) -> Vec<Told> {
        self.input.extend(self.sound.output(self.program));
        self.sound.sent(self.program, usize::MAX);
        core::iter::from_fn(|| next(&mut self.input)).collect()
    }

    fn ask(&mut self, command: u32, write: impl FnOnce(&mut Writer)) -> Told {
        self.number += 1;
        let request = request(command, self.number, write);
        self.sound.receive(self.program, &request);
        let told = self.told();
        let answer = told.iter().find(|told| told.1 == self.number);
        answer.expect("no answer").clone()
    }

    /// The answer is its channel.
    fn open(&mut self, wanted: &Wanted) -> u32 {
        let told = self.ask(CREATE_STREAM, |to| wanted.write(to));
        assert_eq!(told.0, REPLY);
        Reader(&told.2).u32().unwrap()
    }

    fn play(&mut self, channel: u32, sound: &[u8]) {
        for part in sound.chunks(60_000) {
            let message = message(channel, 0, 0, part);
            self.sound.receive(self.program, &message);
        }
    }

    /// Everything until nothing plays.
    fn listen(&mut self) -> Vec<Frame> {
        let mut all = Vec::new();
        while self.sound.is_active() {
            let mut part = [[0; 2]; PERIOD];
            self.sound.set_delay(0);
            self.sound.mix(&mut part);
            all.extend(part);
            assert!(all.len() < 60 * RATE as usize);
        }
        all
    }

    fn cork(&mut self, channel: u32, is_corked: bool) {
        self.ask(CORK, |to| {
            to.u32(channel);
            to.bool(is_corked);
        });
    }

    /// Play all of a stream at once.
    fn hear(wanted: &Wanted, sound: &[u8]) -> Vec<Frame> {
        let mut direct = Direct::new();
        let channel = direct.open(wanted);
        direct.play(channel, sound);
        let drained = request(DRAIN, 1000, |to| to.u32(channel));
        direct.sound.receive(direct.program, &drained);
        let all = direct.listen();
        assert!(direct.told().contains(&Told(REPLY, 1000, Vec::new())));
        all
    }
}

fn bytes(samples: &[i16]) -> Vec<u8> {
    samples.iter().flat_map(|s| s.to_le_bytes()).collect()
}

/// Both sides the same, 20000 at its loudest.
fn tone(frequency: f64, rate: u32, seconds: f64) -> Vec<u8> {
    let one = |i| (20_000.0 * (2.0 * PI * frequency * f64::from(i) / f64::from(rate)).sin()) as i16;
    let count = (f64::from(rate) * seconds) as u32;
    let samples: Vec<i16> = (0..count).flat_map(|i| [one(i); 2]).collect();
    bytes(&samples)
}

/// The amplitude of the left side's best sine of this frequency, and what is left without it, in decibels below it.
fn sine(sound: &[Frame], frequency: f64) -> (f64, f64) {
    let angle = |i: usize| 2.0 * PI * frequency * i as f64 / f64::from(RATE);
    let x = |i: usize| f64::from(sound[i][0]);
    let (mut cc, mut ss, mut cs, mut xc, mut xs) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for i in 0..sound.len() {
        let (s, c) = angle(i).sin_cos();
        (cc, ss, cs) = (cc + c * c, ss + s * s, cs + c * s);
        (xc, xs) = (xc + x(i) * c, xs + x(i) * s);
    }
    let det = cc * ss - cs * cs;
    let (a, b) = ((xc * ss - xs * cs) / det, (xs * cc - xc * cs) / det);
    let left = |i: usize| x(i) - a * angle(i).cos() - b * angle(i).sin();
    let left: f64 = (0..sound.len()).map(|i| left(i).powi(2)).sum();
    let power = (a * a + b * b) / 2.0;
    (
        a.hypot(b),
        10.0 * (left / sound.len() as f64 / power).log10(),
    )
}

#[test]
fn sound_at_our_rate_comes_through_unchanged() {
    let samples: Vec<i16> = (0..90_000u32).map(|i| (i * 7919) as i16).collect();
    let heard = Direct::hear(&Wanted::new(3, 2, RATE), &bytes(&samples));
    let (sound, silence) = heard.as_flattened().split_at(samples.len());
    assert_eq!(sound, samples);
    assert!(silence.iter().all(|sample| *sample == 0));
}

#[test]
fn every_kind_of_sample_is_read() {
    let kinds: [(u8, [Vec<u8>; 2]); 11] = [
        (0, [vec![192], vec![64]]),
        (3, [vec![0, 0x40], vec![0, 0xc0]]),
        (4, [vec![0x40, 0], vec![0xc0, 0]]),
        (5, [0.5f32, -0.5].map(|x| x.to_le_bytes().to_vec())),
        (6, [0.5f32, -0.5].map(|x| x.to_be_bytes().to_vec())),
        (
            7,
            [1 << 30, -1 << 30].map(|x: i32| x.to_le_bytes().to_vec()),
        ),
        (
            8,
            [1 << 30, -1 << 30].map(|x: i32| x.to_be_bytes().to_vec()),
        ),
        (9, [vec![0, 0, 0x40], vec![0, 0, 0xc0]]),
        (10, [vec![0x40, 0, 0], vec![0xc0, 0, 0]]),
        (
            11,
            [1 << 22, 0xc0_0000].map(|x: i32| x.to_le_bytes().to_vec()),
        ),
        (
            12,
            [1 << 22, 0xc0_0000].map(|x: i32| x.to_be_bytes().to_vec()),
        ),
    ];
    for (format, sides) in kinds {
        let heard = Direct::hear(&Wanted::new(format, 2, RATE), &sides.concat().repeat(100));
        assert_eq!(heard[..100], [[16384, -16384]; 100], "{format}");
    }
    // Too loud, too quiet, and no number at all.
    let odd = [
        2.0f32,
        -2.0,
        f32::NAN,
        f32::INFINITY,
        1e-30,
        1.0 / 65535.0,
        1.0,
        -1.0,
    ];
    let odd: Vec<u8> = odd.iter().flat_map(|x| x.to_le_bytes()).collect();
    let heard = Direct::hear(&Wanted::new(5, 2, RATE), &odd);
    assert_eq!(
        heard[..4],
        [[32767, -32768], [0, 0], [0, 1], [32767, -32768]]
    );
}

#[test]
fn other_rates_sound_the_same() {
    for rate in [
        8_000, 11_025, 22_050, 44_100, 47_999, 88_200, 96_000, 192_000,
    ] {
        for frequency in [100.0, 1000.0, 3400.0] {
            let sound = tone(frequency, rate, 0.5);
            let heard = Direct::hear(&Wanted::new(3, 2, rate), &sound);
            assert!((23_990..25_500).contains(&heard.len()), "{}", heard.len());
            let (amplitude, noise) = sine(&heard[4800..19_200], frequency);
            assert!(
                (19_900.0..20_100.0).contains(&amplitude),
                "{rate} {amplitude}"
            );
            assert!(noise < -75.0, "{rate} {frequency}: {noise}");
        }
    }
    // Our rate cannot carry it. It does not come back as another tone.
    let heard = Direct::hear(&Wanted::new(3, 2, 96_000), &tone(30_000.0, 96_000, 0.5));
    assert!(heard[4800..19_200].iter().flatten().all(|s| s.abs() <= 2));
}

#[test]
fn channels_become_two_sides() {
    let hear = |map: &[u8], samples: &[i16]| {
        let mut wanted = Wanted::new(3, map.len() as u8, RATE);
        wanted.map = Map(map.to_vec());
        Direct::hear(&wanted, &bytes(&samples.repeat(10)))[5]
    };
    assert_eq!(hear(&[0], &[1000]), [1000, 1000]);
    assert_eq!(hear(&[2, 1], &[1000, 3000]), [3000, 1000]);
    // Front, middle, low, back. All at their loudest are just not too loud.
    let six = [1, 2, 3, 7, 5, 6];
    assert_eq!(hear(&six, &[i16::MAX; 6]), [i16::MAX - 1; 2]);
    let [left, right] = hear(&six, &[10_000, 0, 0, 10_000, 0, 0]);
    assert!((4_140..4_145).contains(&left) && right == 0);
}

#[test]
fn programs_play_together_each_with_its_volume() {
    let mut direct = Direct::new();
    let mut wanted = Wanted::new(3, 2, RATE);
    let sound = bytes(&[10_000, -10_000].repeat(9600));
    wanted.buffering = [u32::MAX, 38_400, u32::MAX, u32::MAX];
    // Half as loud for the ear: an eighth.
    wanted.volume = Some(NORMAL / 2);
    let first = direct.open(&wanted);
    wanted.volume = None;
    let second = direct.open(&wanted);
    direct.play(first, &sound);
    direct.play(second, &sound);
    let mut part = [[0; 2]; PERIOD];
    direct.sound.mix(&mut part);
    assert_eq!(part, [[11_250, -11_250]; PERIOD]);
    let streams = direct.ask(STREAMS, |_| {});
    let index = Reader(&streams.2).u32().unwrap();
    direct.ask(SET_STREAM_VOLUME, |to| {
        to.u32(index);
        to.volume(&[NORMAL, 0]);
    });
    direct.sound.mix(&mut part);
    // Not all at once.
    assert!((11_250..11_400).contains(&part[1][0]));
    assert_eq!(part[PERIOD - 1], [20_000, -10_000]);
    direct.ask(SET_STREAM_MUTED, |to| {
        to.u32(index);
        to.bool(true);
    });
    direct.sound.mix(&mut part);
    assert_eq!(part[PERIOD - 1], [10_000, -10_000]);
    // Nobody changes the computer's volume, or another's stream that is not there.
    let refused = direct.ask(SET_SINK_VOLUME, |to| {
        to.u32(0);
        to.no_text();
        to.volume(&[0, 0]);
    });
    assert_eq!(refused.0, ERROR);
    let refused = direct.ask(SET_STREAM_MUTED, |to| {
        to.u32(1000);
        to.bool(true);
    });
    assert_eq!(refused.0, ERROR);
}

#[test]
fn a_program_is_asked_for_more_and_hears_what_happens() {
    let mut direct = Direct::new();
    let mut wanted = Wanted::new(3, 2, RATE);
    wanted.buffering = [u32::MAX, 9600, u32::MAX, 1920];
    let channel = direct.open(&wanted);
    let number = |told: &Told, at: usize| {
        let bytes = told.2[at * 5 + 1..][..4].try_into().unwrap();
        u32::from_be_bytes(bytes)
    };
    let sound = |frames: usize| bytes(&vec![5; frames * 2]);
    let mut part = [[0; 2]; PERIOD];
    direct.play(channel, &sound(480));
    direct.sound.mix(&mut part);
    assert_eq!((part[0], direct.told()), ([0, 0], Vec::new()));
    direct.play(channel, &sound(1920));
    for turn in 0..5 {
        direct.sound.mix(&mut part);
        assert_eq!(part, [[5; 2]; PERIOD]);
        let told = direct.told();
        assert_eq!(told[0].0 == STARTED, turn == 0);
        let asked = told.last().unwrap();
        assert_eq!((asked.0, number(asked, 1)), (REQUEST, 1920));
    }
    direct.sound.mix(&mut part);
    assert_eq!((part[0], direct.told()[0].0), ([0, 0], UNDERFLOW));
    assert!(!direct.sound.is_active());
    // A pause, in which nothing is lost.
    direct.play(channel, &sound(2400));
    direct.cork(channel, true);
    assert!(!direct.sound.is_active());
    direct.sound.mix(&mut part);
    assert_eq!(part[0], [0, 0]);
    direct.cork(channel, false);
    direct.sound.mix(&mut part);
    assert_eq!(part, [[5; 2]; PERIOD]);
    direct.ask(FLUSH, |to| to.u32(channel));
    assert_eq!(direct.listen().iter().flatten().max(), Some(&0));
    // More than there is room for.
    direct.play(channel, &vec![0; 5 << 20]);
    assert!(direct.told().iter().any(|told| told.0 == OVERFLOW));
    direct.ask(DELETE_STREAM, |to| to.u32(channel));
    assert!(!direct.sound.is_active());
}

#[test]
fn sound_can_be_written_over_until_it_is_played() {
    let mut direct = Direct::new();
    let channel = direct.open(&Wanted::new(3, 2, RATE));
    let mut write = |seek, offset, value: i16, frames: usize| {
        let sound = bytes(&vec![value; frames * 2]);
        let message = message(channel, seek, offset, &sound);
        direct.sound.receive(direct.program, &message);
    };
    write(0, 0, 1, 1000);
    // From where it was, from the beginning, from what is played now, and from the end.
    write(0, -400, 2, 100);
    write(1, 0, 3, 100);
    write(2, 800, 4, 100);
    write(3, 400, 5, 100);
    direct.ask(TRIGGER, |to| to.u32(channel));
    let heard = direct.listen();
    let parts: [(core::ops::Range<usize>, i16); 8] = [
        (0..100, 3),
        (100..200, 1),
        (200..300, 4),
        (300..900, 1),
        (900..1000, 2),
        (1000..1100, 0),
        (1100..1200, 5),
        (1200..1300, 0),
    ];
    for (range, value) in parts {
        assert_eq!(
            heard[range.clone()],
            vec![[value; 2]; range.len()],
            "{range:?}"
        );
    }
}

/// What a program played, without the silence around it.
fn played(sound: &Mutex<Vec<Frame>>) -> Vec<Frame> {
    let begin = Instant::now();
    loop {
        let all = sound.lock().unwrap().clone();
        let loud = |frame: &Frame| frame[0].abs() > 10;
        let (from, to) = (all.iter().position(loud), all.iter().rposition(loud));
        if let (Some(from), Some(to)) = (from, to)
            && to + 2 * PERIOD < all.len()
        {
            return all[from..=to].to_vec();
        }
        assert!(begin.elapsed() < Duration::from_secs(5), "nothing came");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Real programs play a second of a tone, in whatever way they do.
#[test]
fn real_programs_play() {
    let rate = 44_100u32;
    let sound = tone(1000.0, rate, 1.0);
    let len = sound.len() as u32;
    let mut file = [&b"RIFF"[..], &(len + 36).to_le_bytes(), b"WAVEfmt "].concat();
    file.extend(b"\x10\0\0\0\x01\0\x02\0");
    file.extend([rate.to_le_bytes(), (rate * 4).to_le_bytes()].concat());
    file.extend([&b"\x04\0\x10\0data"[..], &len.to_le_bytes(), &sound].concat());
    let path = folder().join("tone.wav");
    std::fs::write(&path, file).unwrap();
    let path = path.to_str().unwrap();
    let alsa = folder().join("alsa");
    std::fs::write(&alsa, "</usr/share/alsa/alsa.conf>\npcm.!default pulse\n").unwrap();
    let location = format!("location={path}");
    let programs: [&[&str]; 4] = [
        &["paplay", path],
        &["paplay", "--latency-msec=200", path],
        &["aplay", "-q", path],
        &[
            "gst-launch-1.0",
            "-q",
            "filesrc",
            &location,
            "!",
            "wavparse",
            "!",
            "pulsesink",
        ],
    ];
    std::thread::scope(|scope| {
        for (i, args) in programs.iter().enumerate() {
            let alsa = &alsa;
            scope.spawn(move || {
                let (path, sound) = ours(&format!("real{i}"));
                let status = Command::new(args[0])
                    .args(&args[1..])
                    .env("PULSE_SERVER", format!("unix:{}", path.display()))
                    .env("ALSA_CONFIG_PATH", alsa)
                    .env("HOME", folder())
                    .status();
                assert!(status.expect(args[0]).success(), "{args:?}");
                let sound = played(&sound);
                assert!(
                    (47_900..48_100).contains(&sound.len()),
                    "{args:?} {}",
                    sound.len()
                );
                let (amplitude, noise) = sine(&sound[1000..47_000], 1000.0);
                assert!(
                    (19_900.0..20_100.0).contains(&amplitude),
                    "{args:?} {amplitude}"
                );
                assert!(noise < -75.0, "{args:?} {noise}");
            });
        }
    });
}

#[test]
fn a_program_that_breaks_the_protocol_has_to_go() {
    // Nothing before it said who it is.
    let mut sound = Sound::new();
    let program = sound.connect(1);
    sound.receive(program, &request(SERVER, 1, |_| {}));
    assert!(sound.has_ended(program));
    // One that is too old, and hears so.
    let program = sound.connect(1);
    let old = request(AUTH, 1, |to| {
        to.u32(12);
        to.0.extend(b"x\0\0\0\0");
    });
    sound.receive(program, &old);
    assert!(sound.has_ended(program) && !sound.output(program).is_empty());
    // A message longer than all.
    let program = sound.connect(1);
    sound.receive(program, &[0xff; HEADER]);
    assert!(sound.has_ended(program));
    // Sound that nobody can play is only refused.
    let mut direct = Direct::new();
    for (format, channels, rate) in [(3, 2, 0), (3, 0, 48_000), (3, 33, 48_000), (99, 2, 48_000)] {
        let wanted = Wanted::new(format, channels, rate);
        let refused = direct.ask(CREATE_STREAM, |to| wanted.write(to));
        assert_eq!(refused.0, ERROR);
        assert_eq!(Reader(&refused.2).u32(), Some(Refusal::Invalid as u32));
    }
    // One that never reads.
    let mut direct = Direct::new();
    for _ in 0..20_000 {
        let request = request(SINKS, 1, |_| {});
        direct.sound.receive(direct.program, &request);
    }
    assert!(direct.sound.has_ended(direct.program));
    assert!(direct.sound.output(direct.program).len() <= MAX_WAITING);
}

fn any_value() -> impl Strategy<Value = Vec<u8>> {
    let number = prop_oneof![
        Just(0u32),
        Just(1),
        Just(2),
        Just(u32::MAX),
        Just(1920),
        any::<u32>()
    ];
    let write = |write: fn(&mut Writer, u32)| {
        move |number| {
            let mut to = Writer::default();
            write(&mut to, number);
            to.0
        }
    };
    prop_oneof![
        8 => number.prop_map(write(|to, number| to.u32(number))),
        2 => any::<u32>().prop_map(write(|to, number| to.bool(number % 2 == 0))),
        1 => any::<u32>().prop_map(write(|to, number| to.time([number, 5]))),
        1 => any::<u32>().prop_map(write(|to, _| to.text(SINK_NAME))),
        1 => any::<u32>().prop_map(write(|to, number| to.volume(&[number, NORMAL]))),
        1 => any::<u32>().prop_map(write(|to, _| to.properties(&Properties::new()))),
    ]
}

proptest! {
    /// Whatever a program sends, nothing of it breaks the server.
    #[test]
    fn anything_can_be_sent(
        streams in prop::collection::vec(
            (0u8..14, 0u8..34, prop_oneof![1u32..800_000, Just(44_100), Just(0)], any::<[u32; 4]>(), any::<Option<u32>>()),
            0..3,
        ),
        steps in prop::collection::vec(
            (0u32..110, 0u32..3, prop::collection::vec(any_value(), 0..5), any::<i64>(), 0u32..5, 0usize..3000),
            0..30,
        ),
    ) {
        let mut direct = Direct::new();
        for (format, channels, rate, buffering, volume) in streams {
            let mut wanted = Wanted::new(format, channels, rate);
            (wanted.buffering, wanted.volume) = (buffering.map(|b| b % 200_000), volume);
            let new = request(CREATE_STREAM, 1, |to| wanted.write(to));
            direct.sound.receive(direct.program, &new);
        }
        for (command, channel, values, offset, seek, len) in steps {
            let command = request(command, 2, |to| {
                to.u32(channel);
                to.0.extend(values.concat());
            });
            let mut other = direct.sound.connect(2);
            direct.sound.receive(other, &request(AUTH, 1, greet));
            for (program, offset) in [(direct.program, offset % 10_000 * 4), (other, offset)] {
                direct.sound.receive(program, &command);
                direct.sound.receive(program, &message(channel, seek, offset, &vec![7; len / 4 * 4]));
            }
            let mut part = [[0; 2]; 100];
            direct.sound.mix(&mut part);
            direct.told();
            direct.sound.disconnect(core::mem::take(&mut other));
        }
    }

    #[test]
    fn any_bytes_can_be_sent(bytes in prop::collection::vec(any::<u8>(), 0..400)) {
        let mut direct = Direct::new();
        direct.sound.receive(direct.program, &message(COMMAND, 0, 0, &bytes));
        direct.sound.receive(direct.program, &bytes);
        direct.sound.mix(&mut [[0; 2]; 100]);
    }
}
