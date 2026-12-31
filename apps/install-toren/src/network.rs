// SPDX-License-Identifier: MIT OR Apache-2.0
//! The network, as the driver VM tells about it (`user/wifi-protocol.rs`). Nothing here is needed to install: it shows that
//! the network works, and the network that is joined goes to the installed Toren.

use crate::wifi::{
    CABLE, EXPOSED, JOIN, JOIN_MAX, JOINED, LOOK, NEARBY, NO_LOGIN, OTHER_LOGIN, PASSWORD_LOGIN,
    STATE, WRONG_PASSWORD, encode, name, networks,
};
use alloc::vec::Vec;
use zeroize::Zeroizing;

/// So many questions pass between two looks for networks, which take the card some seconds.
const LOOK_EACH: u8 = 14;

pub struct Near {
    /// Whoever has the access point chose it.
    pub name: Vec<u8>,
    pub login: u8,
    /// 0 to 100.
    pub strength: u8,
}

#[derive(Default)]
pub struct Network {
    /// As protocol 11 numbers it. `None`: nobody has answered.
    pub status: Option<u8>,
    pub cable: bool,
    /// What the status is about.
    pub about: Vec<u8>,
    /// The strongest first.
    pub near: Vec<Near>,
    pub chosen: Option<usize>,
    /// Name and password of the last attempt.
    tried: Option<Zeroizing<Vec<u8>>>,
    /// The driver VM has it: from now on the status is about it.
    is_sent: bool,
    /// The attempt that got through.
    joined: Option<Zeroizing<Vec<u8>>>,
    turn: u8,
}

impl Network {
    /// What to ask next, for as long as the page is open.
    pub fn question(&mut self) -> u32 {
        let turn = self.turn;
        self.turn = (turn + 1) % LOOK_EACH;
        match turn {
            0 => LOOK,
            _ if turn % 2 == 1 => STATE,
            _ => NEARBY,
        }
    }

    /// `None`: there was no answer. Returns whether the password that was just tried is wrong.
    pub fn take(&mut self, asked: u32, answer: Option<&[u8]>) -> bool {
        match (asked, answer) {
            (STATE, Some([status, about @ ..])) => {
                self.cable = status & CABLE != 0;
                let status = status & !(CABLE | EXPOSED);
                self.status = Some(status);
                self.about = about.into();
                let is_tried = |tried: &Zeroizing<Vec<u8>>| name(tried) == about;
                let is_ours = self.is_sent && self.tried.as_ref().is_some_and(is_tried);
                if status == JOINED && is_ours {
                    self.joined = self.tried.take();
                }
                return status == WRONG_PASSWORD && core::mem::take(&mut self.is_sent);
            }
            (JOIN, _) => self.is_sent = answer.is_some(),
            (NEARBY, Some(list)) if !list.is_empty() => {
                let old = self.choice().map(|near| near.name.clone());
                self.near = networks(list)
                    .map(|(name, login, strength)| Near {
                        name: name.into(),
                        login: login.min(OTHER_LOGIN),
                        strength: strength.min(100),
                    })
                    .collect();
                let mut near = self.near.iter();
                self.chosen = old.and_then(|old| near.position(|near| near.name == old));
            }
            (STATE, None) => {
                *self = Self {
                    joined: self.joined.take(),
                    turn: self.turn,
                    ..Self::default()
                }
            }
            _ => {}
        }
        false
    }

    pub fn choice(&self) -> Option<&Near> {
        self.near.get(self.chosen?)
    }

    pub fn needs_password(&self) -> bool {
        self.choice()
            .is_some_and(|near| near.login == PASSWORD_LOGIN)
    }

    /// The request that joins the chosen network. `None`: it cannot be joined, or not with this password.
    pub fn request(&self, password: &str) -> Option<Zeroizing<Vec<u8>>> {
        let near = self.choice()?;
        let password = match near.login {
            NO_LOGIN => &[],
            PASSWORD_LOGIN if !password.is_empty() => password.as_bytes(),
            _ => return None,
        };
        let mut out = Zeroizing::new([0; JOIN_MAX]);
        let length = encode(&near.name, false, password, &mut out)?;
        Some(Zeroizing::new(out[..length].to_vec()))
    }

    /// The operation and what is sent with it.
    pub fn join(&mut self, password: &str) -> Option<(u32, Zeroizing<Vec<u8>>)> {
        let request = self.request(password)?;
        self.tried = Some(request.clone());
        self.is_sent = false;
        Some((JOIN, request))
    }

    /// For the installed Toren. Empty: none. An open network is not remembered, since anybody can have one of its name.
    pub fn kept(&self) -> Zeroizing<Vec<u8>> {
        let kept = self.joined.clone().unwrap_or_default();
        let is_open = kept.len() <= 2 + name(&kept).len();
        if is_open { Zeroizing::default() } else { kept }
    }

    pub fn forget(&mut self) {
        self.tried = None;
        self.joined = None;
    }
}
