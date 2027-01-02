// SPDX-License-Identifier: MIT OR Apache-2.0
//! An installed app's own session bus (D-Bus), where its processes find each other, with the crate `linux/bus`. It
//! leads to nothing outside the app, except that the user can be asked for a file there (`windows.rs`). It answers in the thread that saw the request, because it never waits for anything.

use super::USER;
use super::host::FileService;
use crate::app;
use crate::files::Disk;
use alloc::vec::Vec;
use linux_image::places::DOWNLOADS;
use toren_bus::portal::{Answer, Portal, Question, Scheme, Shown};
use toren_bus::{Bus, Program};
use toren_linux::shared::{FromProgram, Group, Memory, Served};
use toren_linux::{HostError, Server};

type Files = Disk<FileService>;

pub struct AppBus {
    bus: Bus,
    portal: Portal,
    programs: Vec<(Served, Program)>,
}

impl AppBus {
    /// Programs can connect from now on.
    pub fn start<M: Memory>(
        group: &mut Group<Files, M>,
        random: [u8; 16],
        scheme: Scheme,
    ) -> Result<AppBus, HostError> {
        group.serve(Server::Bus)?;
        let mut bus = Bus::new(random, USER);
        Ok(AppBus {
            portal: Portal::start(&mut bus, scheme),
            bus,
            programs: Vec::new(),
        })
    }

    /// Do everything that can be done now.
    pub fn serve<M: Memory>(&mut self, group: &mut Group<Files, M>) {
        while group.has_news(Server::Bus) {
            while let Some(program) = group.accept_for(Server::Bus) {
                let number = self.bus.connect(program.program());
                self.programs.push((program, number));
            }
            for (program, number) in &self.programs {
                if receive(&mut self.bus, group, program, *number).is_err() {
                    self.bus.end(*number);
                }
            }
            self.send(group);
        }
    }

    /// As [`Portal::open_file`].
    pub fn open_file<M: Memory>(
        &mut self,
        group: &mut Group<Files, M>,
        id: &str,
        path: &[u8],
    ) -> bool {
        let is_sent = self.portal.open_file(&mut self.bus, id, path);
        self.send(group);
        is_sent
    }

    /// As [`Portal::has_taken`].
    pub fn has_taken(&self) -> Option<bool> {
        self.portal.has_taken()
    }

    /// There is something to ask the user, or to show.
    pub fn has_question(&self) -> bool {
        self.portal.has_question() || self.portal.wants_to_show()
    }

    /// As [`Portal::shown`].
    pub fn shown(&mut self) -> Option<Shown> {
        self.portal.shown()
    }

    /// As [`Portal::has_shown`].
    pub fn has_shown<M: Memory>(&mut self, group: &mut Group<Files, M>, shown: Shown, does: bool) {
        self.portal.has_shown(&mut self.bus, shown, does);
        self.send(group);
    }

    pub fn question(&mut self) -> Option<Question> {
        self.portal.question()
    }

    pub fn answer<M: Memory>(
        &mut self,
        group: &mut Group<Files, M>,
        question: u32,
        answer: Answer<'_>,
    ) {
        self.portal.answer(&mut self.bus, question, answer);
        self.send(group);
    }

    /// Those who are gone or have to go can leave something to say to the others.
    fn send<M: Memory>(&mut self, group: &mut Group<Files, M>) {
        loop {
            self.portal.serve(&mut self.bus);
            for (program, number) in &self.programs {
                if send(&mut self.bus, group, program, *number).is_err() {
                    self.bus.end(*number);
                }
            }
            let has_ended = |(_, number): &mut (Served, Program)| self.bus.has_ended(*number);
            let ended: Vec<_> = self.programs.extract_if(.., has_ended).collect();
            if ended.is_empty() {
                return;
            }
            for (program, number) in ended {
                self.bus.disconnect(number);
                group.disconnect(program);
            }
        }
    }
}

fn receive<M: Memory>(
    bus: &mut Bus,
    group: &mut Group<Files, M>,
    program: &Served,
    number: Program,
) -> Result<(), HostError> {
    let mut data = [0; 4096];
    let mut files = Vec::new();
    while !bus.has_ended(number) {
        let received = group.receive_noting(program, &mut data, |file| files.push(file));
        // Only where they are matters to anybody here, if that is where the app fetches to.
        for file in files.drain(..) {
            let disk = group.files();
            let is_fetched = |file: &_| disk.place_name(*file) == Some(DOWNLOADS.as_bytes());
            let file = file.filter(is_fetched);
            let path = file.map(|file| disk.path_in_place(file).unwrap_or_default());
            let path = path.map(|path| match &path[..] {
                [] => app::FETCHED.1.to_vec(),
                _ => [app::FETCHED.1, b"/", &path].concat(),
            });
            bus.pass(number, &path.unwrap_or_default());
        }
        match received {
            FromProgram::Nothing => break,
            FromProgram::Data(len, files) => {
                // The bus passes none on.
                for file in files.into_iter().flatten() {
                    group.release_sent_file(file);
                }
                bus.receive(number, data.get(..len).unwrap_or_default());
            }
            FromProgram::End => return Err(HostError::Broken),
        }
    }
    Ok(())
}

fn send<M: Memory>(
    bus: &mut Bus,
    group: &mut Group<Files, M>,
    program: &Served,
    number: Program,
) -> Result<(), HostError> {
    loop {
        match group.send_to(program, bus.output(number), &[])? {
            0 => return Ok(()),
            len => bus.sent(number, len),
        }
    }
}
