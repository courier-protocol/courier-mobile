//! Table of the peripherals: the identifier of the platform, the handle for the state machine,
//! and the connection.

use courier_gateway::{BleAddr, ConnId, Duration, Eid, Instant};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const PEERS_MAX: usize = 512;
/// A UUID has 36 characters.
const PEER_TEXT_MAX: usize = 64;
/// A device in range is heard within this time. The protocol permits an advertising interval of up
/// to 10.24 s (spec 4.1).
const RANGE: Duration = Duration::from_secs(30);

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
    seen_at: Instant,
    used: u64,
}

/// Takes the place of the EID that a wake advertisement does not have. It depends on the peripheral
/// only, so that the hold-down still applies after a new start of the app.
pub(crate) fn stand_in(peer: &str) -> Eid {
    // FNV-1a
    let h = peer.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    });
    Eid::full(h.to_be_bytes()).truncated()
}

#[derive(Default)]
pub(crate) struct Peers {
    map: BTreeMap<String, Peer>,
    next: u64,
}

impl Peers {
    /// The entry of a peripheral that advertised `eid`. Removes the least recently used entry
    /// without a connection if the table is full. `None`: the identifier is too long.
    pub fn seen(&mut self, peer: &str, eid: Eid, now: Instant) -> Option<&mut Peer> {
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
                seen_at: now,
                used: n,
            };
            self.map.insert(peer.into(), new);
        }
        let p = self.map.get_mut(peer)?;
        p.used = n;
        p.seen_at = now;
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

    /// Devices with a connection or a recent advertisement. A device keeps its EID when it changes
    /// its address, so it counts once.
    pub fn in_range(&self, now: Instant) -> usize {
        let near =
            |p: &&Peer| matches!(p.link, Link::Open(_)) || !now.reached(p.seen_at.plus(RANGE));
        let eids: BTreeSet<_> = self.map.values().filter(near).map(|p| p.eid).collect();
        eids.len()
    }

    /// The next time at which `in_range` can become smaller.
    pub fn range_ends(&self, now: Instant) -> Option<Instant> {
        let ends = self.map.values().map(|p| p.seen_at.plus(RANGE));
        ends.filter(|t| !now.reached(*t)).min()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.map.len()
    }
}
