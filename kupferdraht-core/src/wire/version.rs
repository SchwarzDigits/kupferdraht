// SPDX-FileCopyrightText: 2026 Schwarz Digits KG
// SPDX-License-Identifier: GPL-3.0-only

use crate::error::KupferdrahtError;

/// API versions Kupferdraht knows how to speak, ascending (ADR-0008,
/// revision 2): v14 and v18 of wire-server 5.38.9 answer every route
/// Kupferdraht uses alike (`docs/wire/api-v14-v18-differences.md`), so the
/// `wire/` layer carries no branch on the version — v18 is reached by the
/// path prefix. No v5 compatibility.
pub const CLIENT_SUPPORTED: &[u32] = &[14, 18];

/// Pick the highest of the `offered` versions the server lists too (Step
/// 169): `offered` is [`CLIENT_SUPPORTED`] or the subset a builder pinned,
/// checked by [`ensure_versions_spoken`] first.
///
/// # Errors
/// `KupferdrahtError::Environment` naming both lists when they do not
/// intersect.
pub fn negotiate_api_version(
    offered: &[u32],
    server_supported: &[u32],
) -> Result<u32, KupferdrahtError> {
    offered
        .iter()
        .filter(|v| server_supported.contains(v))
        .max()
        .copied()
        .ok_or_else(|| {
            KupferdrahtError::Environment(format!(
                "no API version overlap: client={offered:?} server={server_supported:?}"
            ))
        })
}

/// Refuse an offer Kupferdraht cannot keep (Step 169): every offered version
/// must be one of [`CLIENT_SUPPORTED`], and there must be one. Runs before
/// any request, so a wrong pin never reaches the backend.
///
/// # Errors
/// `KupferdrahtError::InvalidInput` naming the version Kupferdraht does not
/// speak, or the empty offer.
pub fn ensure_versions_spoken(offered: &[u32]) -> Result<(), KupferdrahtError> {
    if offered.is_empty() {
        return Err(KupferdrahtError::InvalidInput(
            "api_versions: no API version offered".into(),
        ));
    }
    match offered.iter().find(|v| !CLIENT_SUPPORTED.contains(v)) {
        Some(unknown) => Err(KupferdrahtError::InvalidInput(format!(
            "api_versions: Kupferdraht does not speak API version {unknown} (it speaks {CLIENT_SUPPORTED:?})"
        ))),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Step 169: v14 and v18, nothing else (ADR-0008, revision 2).
    #[test]
    fn kupferdraht_speaks_v14_and_v18() {
        assert_eq!(CLIENT_SUPPORTED, &[14, 18]);
    }

    /// Wire 5.38.9 lists v0 to v18: the highest common version wins.
    #[test]
    fn the_highest_common_version_wins() {
        let wire_5_38_9: Vec<u32> = (0..=18).collect();
        assert_eq!(
            negotiate_api_version(CLIENT_SUPPORTED, &wire_5_38_9).expect("overlap"),
            18
        );
    }

    #[test]
    fn v14_where_the_server_stops_there() {
        assert_eq!(
            negotiate_api_version(CLIENT_SUPPORTED, &[14]).expect("overlap"),
            14
        );
    }

    #[test]
    fn v18_alone_is_enough() {
        assert_eq!(
            negotiate_api_version(CLIENT_SUPPORTED, &[18]).expect("overlap"),
            18
        );
    }

    #[test]
    fn no_common_version_is_an_environment_error_naming_both_sides() {
        match negotiate_api_version(CLIENT_SUPPORTED, &[15, 16]) {
            Err(KupferdrahtError::Environment(message)) => {
                assert!(message.contains("[14, 18]"), "{message}");
                assert!(message.contains("[15, 16]"), "{message}");
            }
            other => panic!("expected the environment error, got {other:?}"),
        }
    }

    /// A pin keeps to what Kupferdraht speaks; an unknown version or an
    /// empty offer is refused before any request.
    #[test]
    fn an_offer_outside_the_spoken_versions_is_invalid_input() {
        assert!(ensure_versions_spoken(&[14]).is_ok());
        assert!(ensure_versions_spoken(&[18, 14]).is_ok());
        for bad in [&[15][..], &[14, 19][..], &[][..]] {
            assert!(
                matches!(
                    ensure_versions_spoken(bad),
                    Err(KupferdrahtError::InvalidInput(_))
                ),
                "{bad:?} must be refused"
            );
        }
    }
}
