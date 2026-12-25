//! Table of the peripherals: the identifier of the platform, the handle for the state machine,
//! and the connection.

use courier_gateway::{BleAddr, ConnId, Eid, Instant};
use std::collections::BTreeMap;

pub(crate) const PEERS_MAX: usize = 512;
/// A UUID has 36 characters.
const PEER_TEXT_MAX: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Link {
    None,
    /// The attempt ends at this time.
    Connecting(Instant),
    Open(ConnId),
}

pub(crate) struct Peer {
    pub addr: BleAddr,
    pub link: Link,
    /// EID of the last advertisement before the connection.
    pub eid: Eid,
    used: u64,
}

#[derive(Default)]
pub(crate) struct Peers {
    map: BTreeMap<String, Peer>,
    next: u64,
}

impl Peers {
    /// The entry of a peripheral that advertised `eid`. Removes the least recently used entry
    /// without a connection if the table is full. `None`: the identifier is too long.
    pub fn seen(&mut self, peer: &str, eid: Eid) -> Option<&mut Peer> {
        if peer.is_empty() || peer.len() > PEER_TEXT_MAX {
            return None;
        }
        self.next += 1;
        let n = self.next;
        if !self.map.contains_key(peer) {
            if self.map.len() >= PEERS_MAX {
                let free = self.map.iter().filter(|(_, p)| p.link == Link::None);
                let old = free.min_by_key(|(_, p)| p.used).map(|(k, _)| k.clone());
                self.map.remove(&old?);
            }
            let b = n.to_be_bytes();
            let new = Peer {
                addr: BleAddr([b[2], b[3], b[4], b[5], b[6], b[7]]),
                link: Link::None,
                eid,
                used: n,
            };
            self.map.insert(peer.into(), new);
        }
        let p = self.map.get_mut(peer)?;
        p.used = n;
        if p.link == Link::None {
            p.eid = eid;
        }
        Some(p)
    }

    pub fn get_mut(&mut self, peer: &str) -> Option<&mut Peer> {
        self.map.get_mut(peer)
    }

    /// The connection of a peripheral.
    pub fn conn(&self, peer: &str) -> Option<ConnId> {
        match self.map.get(peer)?.link {
            Link::Open(c) => Some(c),
            _ => None,
        }
    }

    pub fn by_conn(&mut self, conn: ConnId) -> Option<(&String, &mut Peer)> {
        self.map
            .iter_mut()
            .find(|(_, p)| p.link == Link::Open(conn))
    }

    pub fn by_addr(&mut self, addr: BleAddr) -> Option<(&String, &mut Peer)> {
        self.map.iter_mut().find(|(_, p)| p.addr == addr)
    }

    /// Peripherals with a connection or an attempt.
    pub fn linked(&self) -> impl Iterator<Item = (&String, &Peer)> {
        self.map.iter().filter(|(_, p)| p.link != Link::None)
    }

    pub fn open(&self) -> usize {
        let open = |p: &&Peer| matches!(p.link, Link::Open(_));
        self.map.values().filter(open).count()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.map.len()
    }
}
