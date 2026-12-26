//! Reads DNS answers, which tell which name belongs to an address.
//!
//! Packets are untrusted input: every read is bounds-checked, and an answer
//! only counts when the matching question was seen before.

use super::clean_name;
use std::collections::VecDeque;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

const HEADER: usize = 12;
const PORT: u16 = 53;

/// A UDP packet on its way between a program and a DNS server.
#[derive(Clone, Copy, Debug)]
pub struct Packet<'a> {
    from: (IpAddr, u16),
    to: (IpAddr, u16),
    message: &'a [u8],
}

impl<'a> Packet<'a> {
    /// `data` starts with the IP header.
    pub fn read(data: &'a [u8]) -> Option<Self> {
        const UDP: u8 = 17;
        let (addresses, udp) = match data.first()? >> 4 {
            4 if *data.get(9)? == UDP => {
                let address = |at: usize| {
                    data.get(at..)?.first_chunk::<4>().map(|bytes| IpAddr::from(Ipv4Addr::from(*bytes)))
                };
                ((address(12)?, address(16)?), data.get(usize::from(data[0] & 0xf) * 4..)?)
            }
            6 if *data.get(6)? == UDP => {
                let address = |at: usize| {
                    data.get(at..)?.first_chunk::<16>().map(|bytes| IpAddr::from(Ipv6Addr::from(*bytes)))
                };
                ((address(8)?, address(24)?), data.get(40..)?)
            }
            _ => return None,
        };
        let message = udp.get(8..)?;
        Some(Self {
            from: (addresses.0, u16_at(udp, 0)?),
            to: (addresses.1, u16_at(udp, 2)?),
            message: message.get(..usize::from(u16_at(udp, 4)?).checked_sub(8)?).unwrap_or(message),
        })
    }
}

/// Questions without an answer yet: server, program and number.
#[derive(Debug, Default)]
pub struct Questions(VecDeque<(IpAddr, (IpAddr, u16), u16)>);

impl Questions {
    const MOST: usize = 500;

    /// Returns a name and its addresses when `packet` answers a known question.
    pub fn follow(&mut self, packet: &Packet<'_>) -> Option<(String, Vec<IpAddr>)> {
        const ANSWER: u16 = 0x8000;
        let number = u16_at(packet.message, 0)?;
        if u16_at(packet.message, 2)? & ANSWER == 0 {
            if packet.to.1 == PORT {
                if self.0.len() == Self::MOST {
                    self.0.pop_front();
                }
                self.0.push_back((packet.to.0, packet.from, number));
            }
            return None;
        }
        let question = (packet.from.0, packet.to, number);
        let known = packet.from.1 == PORT && self.0.contains(&question);
        known.then(|| {
            self.0.retain(|other| *other != question);
            answer(packet.message)
        })?
    }
}

/// The name that was asked for, and its addresses. Aliases in between and
/// everything after the answers are skipped.
fn answer(message: &[u8]) -> Option<(String, Vec<IpAddr>)> {
    const ERROR: u16 = 0xf;
    const INTERNET: u16 = 1;
    const A: u16 = 1;
    const AAAA: u16 = 28;
    if u16_at(message, 2)? & ERROR != 0 || u16_at(message, 4)? != 1 {
        return None;
    }
    let (name, end) = question_name(message)?;
    let mut at = end + 4; // Type and class
    let mut addresses = Vec::new();
    for _ in 0..u16_at(message, 6)?.min(100) {
        at = skip_name(message, at)?;
        let (kind, class) = (u16_at(message, at)?, u16_at(message, at + 2)?);
        let len = usize::from(u16_at(message, at + 8)?);
        let data = message.get(at + 10..at + 10 + len)?;
        match (kind, class, data.first_chunk::<4>(), data.first_chunk::<16>()) {
            (A, INTERNET, Some(v4), None) if len == 4 => addresses.push(Ipv4Addr::from(*v4).into()),
            (AAAA, INTERNET, _, Some(v6)) if len == 16 => {
                addresses.push(Ipv6Addr::from(*v6).to_canonical());
            }
            _ => {}
        }
        at += 10 + len;
    }
    (!addresses.is_empty()).then_some((name, addresses))
}

/// The name in the question, which is never compressed, and where it ends.
fn question_name(message: &[u8]) -> Option<(String, usize)> {
    let mut at = HEADER;
    let mut name = String::new();
    loop {
        let len = usize::from(*message.get(at)?);
        at += 1;
        if len == 0 {
            break;
        }
        if len > 63 || name.len() > 253 {
            return None;
        }
        if !name.is_empty() {
            name.push('.');
        }
        name.push_str(std::str::from_utf8(message.get(at..at + len)?).ok()?);
        at += len;
    }
    Some((clean_name(&name)?, at))
}

fn skip_name(message: &[u8], mut at: usize) -> Option<usize> {
    loop {
        match usize::from(*message.get(at)?) {
            0 => return Some(at + 1),
            len @ 1..=63 => at += 1 + len,
            pointer if pointer & 0xc0 == 0xc0 => return Some(at + 2),
            _ => return None,
        }
    }
}

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(data.get(at..at.checked_add(2)?)?.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A question for "www.example.com", and its answer: an alias and an address.
    fn message(number: u16, flags: u16, answers: &[(u16, &[u8])]) -> Vec<u8> {
        let counts = [1, answers.len() as u16, 0, 0];
        let mut out: Vec<u8> = [number, flags].into_iter().chain(counts).flat_map(u16::to_be_bytes).collect();
        out.extend(b"\x03WWW\x07example\x03com\0\0\x01\0\x01");
        for (kind, data) in answers {
            out.extend([0xc0, 12]);
            out.extend(kind.to_be_bytes());
            out.extend([0, 1, 0, 0, 0, 60, 0, data.len() as u8]);
            out.extend(*data);
        }
        out
    }

    fn packet(from: ([u8; 4], u16), to: ([u8; 4], u16), message: &[u8]) -> Vec<u8> {
        let mut out = vec![0x45, 0, 0, 0, 0, 0, 0, 0, 64, 17, 0, 0];
        out.extend(from.0.into_iter().chain(to.0));
        for part in [from.1, to.1, message.len() as u16 + 8, 0] {
            out.extend(part.to_be_bytes());
        }
        out.extend(message);
        out
    }

    const PROGRAM: ([u8; 4], u16) = ([10, 0, 0, 2], 40_000);
    const SERVER: ([u8; 4], u16) = ([10, 0, 0, 1], 53);

    #[test]
    fn answers_need_a_question() {
        let mut questions = Questions::default();
        let answer = message(7, 0x8180, &[(5, b"\x03cdn\xc0\x10"), (1, &[192, 0, 2, 1])]);
        let answer = packet(SERVER, PROGRAM, &answer);
        assert_eq!(questions.follow(&Packet::read(&answer).unwrap()), None);

        let question = packet(PROGRAM, SERVER, &message(7, 0x0100, &[]));
        assert_eq!(questions.follow(&Packet::read(&question).unwrap()), None);
        let other = packet(([10, 0, 0, 66], 53), PROGRAM, &answer[28..]);
        assert_eq!(questions.follow(&Packet::read(&other).unwrap()), None);
        let found = questions.follow(&Packet::read(&answer).unwrap()).unwrap();
        assert_eq!(found, ("www.example.com".into(), vec![[192, 0, 2, 1].into()]));
        assert_eq!(questions.follow(&Packet::read(&answer).unwrap()), None);
    }

    #[test]
    fn reads_ipv6_packets() {
        let mut data = vec![0x60, 0, 0, 0, 0, 0, 17, 64];
        data.extend([[0xfd; 16], [0xfe; 16]].concat());
        data.extend([0, 53, 1, 0, 0, 12, 0, 0, 1, 2, 3, 4]);
        let packet = Packet::read(&data).unwrap();
        assert_eq!((packet.from.1, packet.to.1, packet.message), (53, 256, &[1, 2, 3, 4][..]));
    }

    #[test]
    fn broken_packets_are_ignored() {
        let good = message(7, 0x8180, &[(28, &[0x20; 16]), (1, &[192, 0, 2, 1])]);
        assert_eq!(answer(&good).unwrap().1.len(), 2);
        for cut in 0..good.len() {
            let _ = answer(&good[..cut]);
            let _ = Packet::read(&packet(SERVER, PROGRAM, &good)[..cut]);
        }
        assert_eq!(answer(&message(7, 0x8183, &[(1, &[192, 0, 2, 1])])), None); // No such name.
        let mut endless = good.clone();
        endless[12] = 0xc0;
        assert_eq!(answer(&endless), None);
    }
}
