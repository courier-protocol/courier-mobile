//! Discovery format: scan plan, parser of discoveries, GATT UUIDs.
//!
//! iOS in the background reports only devices with a UUID in the list of service UUIDs. The wake
//! advertisement (spec 4.1) has this list and no payload. A new format is a new implementation of [`Discovery`]. The interface to the adapters does not change.

use crate::types::{AppState, DiscoveryFormat, Platform, ScanPlan, ServiceData};
use courier_core::adv::{self, AdvPayload, Profile};
use courier_core::consts::{PROFILE_L_UUID128, TRANSFER_CHAR_UUID128};

pub(crate) trait Discovery: Send {
    /// The scan for this platform and app state. `None`: the format cannot scan there.
    fn plan(&self, platform: Platform, app: AppState) -> Option<ScanPlan>;

    /// The content of one discovery. `None`: no Courier device, or not usable.
    fn read(&self, seen: &Seen<'_>, platform: Platform, app: AppState) -> Option<Found>;

    /// Service and characteristic for `Action::Connect`.
    fn gatt(&self) -> (String, String);
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Found {
    Payload(Profile, AdvPayload),
    /// The device has an uplink. The phone learns the server and the EID after the connection.
    Wake,
}

/// What a platform tells about one advertisement.
pub(crate) struct Seen<'a> {
    pub service_uuids: &'a [String],
    pub service_data: &'a [ServiceData],
}

pub(crate) fn format(f: DiscoveryFormat) -> Box<dyn Discovery> {
    match f {
        DiscoveryFormat::ProfileL => Box::new(ProfileL),
    }
}

/// Text form of a 128-bit UUID, lower case.
pub(crate) fn uuid_text(u: &[u8; 16]) -> String {
    let mut s = String::with_capacity(36);
    for (i, b) in u.iter().enumerate() {
        if matches!(i, 4 | 6 | 8 | 10) {
            s.push('-');
        }
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// Interim profile of spec 4.1: service data with a 128-bit UUID, and the wake advertisement for iOS
/// in the background.
struct ProfileL;

impl Discovery for ProfileL {
    fn plan(&self, platform: Platform, app: AppState) -> Option<ScanPlan> {
        if platform == Platform::Ios && app == AppState::Background {
            return Some(ScanPlan {
                service_uuids: vec![uuid_text(&PROFILE_L_UUID128)],
                service_data_uuids: Vec::new(),
                duplicates: false,
            });
        }
        Some(ScanPlan {
            service_uuids: Vec::new(),
            service_data_uuids: vec![uuid_text(&PROFILE_L_UUID128)],
            duplicates: true,
        })
    }

    fn read(&self, seen: &Seen<'_>, platform: Platform, app: AppState) -> Option<Found> {
        let uuid = uuid_text(&PROFILE_L_UUID128);
        // iOS can add the payload of an earlier advertisement. Its flags can be old, so the list
        // decides.
        if platform == Platform::Ios && app == AppState::Background {
            let listed = seen
                .service_uuids
                .iter()
                .any(|u| u.eq_ignore_ascii_case(&uuid));
            return listed.then_some(Found::Wake);
        }
        let found = seen
            .service_data
            .iter()
            .find(|d| d.uuid.eq_ignore_ascii_case(&uuid))?;
        // The parser of the core checks the length and the version. It reads an AD structure, so
        // the service data gets its header back.
        let mut ad = vec![0, 0x21];
        ad.extend(PROFILE_L_UUID128.iter().rev());
        ad.extend(&found.data);
        ad[0] = u8::try_from(ad.len() - 1).ok()?;
        adv::parse(&ad)
            .filter(|(p, _)| *p == Profile::L)
            .map(|(profile, p)| Found::Payload(profile, p))
    }

    fn gatt(&self) -> (String, String) {
        (
            uuid_text(&PROFILE_L_UUID128),
            uuid_text(&TRANSFER_CHAR_UUID128),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UUID: &str = "c616955a-b6d2-418a-b730-52c9e8818982";

    fn read(uuid: &str, data: &[u8]) -> Option<(Profile, AdvPayload)> {
        let service_data = [
            ServiceData {
                uuid: "0000180f-0000-1000-8000-00805f9b34fb".into(),
                data: vec![100],
            },
            ServiceData {
                uuid: uuid.into(),
                data: data.to_vec(),
            },
        ];
        let seen = Seen {
            service_uuids: &[],
            service_data: &service_data,
        };
        match ProfileL.read(&seen, Platform::Ios, AppState::Foreground)? {
            Found::Payload(profile, p) => Some((profile, p)),
            Found::Wake => panic!("no wake advertisement"),
        }
    }

    #[test]
    fn only_ios_in_the_background_uses_the_list() {
        let uuids = [UUID.to_uppercase()];
        let read = |platform, app| {
            let seen = Seen {
                service_uuids: &uuids,
                service_data: &[],
            };
            ProfileL.read(&seen, platform, app)
        };
        assert_eq!(read(Platform::Ios, AppState::Background), Some(Found::Wake));
        assert_eq!(read(Platform::Ios, AppState::Foreground), None);
        assert_eq!(read(Platform::Android, AppState::Background), None);
    }

    #[test]
    fn profile_l_reads_the_example_of_the_specification() {
        // Appendix B, "Advertisement".
        let data = [0x21, 0x7f, 0x26, 0x3f, 0x1b, 0x9c, 0x42, 0xe8, 0x44, 0x2d];
        let (profile, p) = read(UUID, &data).unwrap();
        assert_eq!(profile, Profile::L);
        assert!(p.flags.data_ready);
        assert_eq!(p.hint, [0x7f, 0x26, 0x3f, 0]);
        assert_eq!(p.eid.as_slice(), &data[4..]);
        assert!(read(&UUID.to_uppercase(), &data).is_some());
        // Other UUID, wrong lengths, other version.
        assert!(read("0000180f-0000-1000-8000-00805f9b34fb", &data).is_none());
        assert!(read(UUID, &data[..9]).is_none());
        assert!(read(UUID, &[data.as_slice(), &[0]].concat()).is_none());
        assert!(read(UUID, &[]).is_none());
        assert!(read(UUID, &[0x21; 300]).is_none());
        let mut v2 = data;
        v2[0] = 0x41;
        assert!(read(UUID, &v2).is_none());
    }

    #[test]
    fn ios_in_the_background_scans_for_the_list() {
        let plan = |p, a| ProfileL.plan(p, a);
        let s = plan(Platform::Ios, AppState::Background).unwrap();
        assert_eq!(s.service_uuids, [UUID]);
        assert!(s.service_data_uuids.is_empty() && !s.duplicates);
        for (p, a) in [
            (Platform::Ios, AppState::Foreground),
            (Platform::Android, AppState::Foreground),
            (Platform::Android, AppState::Background),
        ] {
            let s = plan(p, a).unwrap();
            assert!(s.service_uuids.is_empty() && s.duplicates);
            assert_eq!(s.service_data_uuids, [UUID]);
        }
    }
}
