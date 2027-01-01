//! Choose a local profile without opening, copying or migrating session data.
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};
use telegram_core::DcMode;

pub(crate) fn path(base: &Path, profile: u16, mode: DcMode) -> PathBuf {
    if profile == 0 {
        base.to_owned()
    } else {
        base.with_file_name(mode.profile_basename(profile))
    }
}

pub(crate) fn label(profile: u16) -> String {
    if profile == 0 {
        "Default profile".into()
    } else {
        format!("Separate profile {profile}")
    }
}

pub(crate) fn existing(base: &Path, mode: DcMode) -> Vec<u16> {
    let mut profiles = vec![0];
    if telegram_core::validate_local_profile_parent(base, mode).is_err() {
        return profiles;
    }
    if let Some(parent) = base.parent()
        && let Ok(entries) = fs::read_dir(parent)
    {
        profiles.extend(entries.filter_map(|entry| {
            let entry = entry.ok()?;
            // Filter on the exact lane namespace before inspecting any entry.
            let profile = mode.profile_id(entry.file_name().to_str()?)?;
            if !entry.file_type().ok()?.is_dir() {
                return None;
            }
            Some(profile)
        }));
    }
    profiles.sort_unstable();
    profiles.dedup();
    profiles
}

/// A new choice must point to a path that does not exist. In particular, a
/// profile without its encryption key is never considered a reusable slot.
pub(crate) fn separate(base: &Path, mode: DcMode) -> Result<u16, String> {
    telegram_core::validate_local_profile_parent(base, mode)?;
    for profile in 1..=DcMode::MAX_PROFILES {
        match fs::symlink_metadata(path(base, profile, mode)) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(profile),
            Ok(_) => continue,
            Err(_) => return Err("Cannot find an unused separate profile location.".into()),
        }
    }
    Err("No unused separate profile location remains.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profile_names_are_bounded_sibling_paths() {
        let base = Path::new("/example/data/sedge");
        assert_eq!(path(base, 0, DcMode::Production), base);
        assert_eq!(
            path(base, 7, DcMode::Production),
            Path::new("/example/data/sedge-profile-7")
        );
        assert_eq!(DcMode::Production.profile_id("sedge-profile-7"), Some(7));
        for name in [
            "sedge-profile-0",
            "sedge-profile-01",
            "sedge-profile-4097",
            "sedge-profile-1/../sedge",
            "other-app",
        ] {
            assert_eq!(DcMode::Production.profile_id(name), None);
        }
    }
    #[test]
    fn test_dc_profile_namespace_is_disjoint() {
        let base = Path::new("/example/data/sedge-test-dc");
        assert_eq!(path(base, 0, DcMode::Test), base);
        assert_eq!(
            path(base, 4, DcMode::Test),
            Path::new("/example/data/sedge-test-dc-profile-4")
        );
        assert_eq!(DcMode::Test.profile_id("sedge-test-dc-profile-4"), Some(4));
        assert_eq!(DcMode::Test.profile_id("sedge-profile-4"), None);
        assert_eq!(DcMode::Production.profile_id("sedge-test-dc"), None);
        assert_eq!(DcMode::Test.profile_id("sedge-test-dc-profile-04"), None);
    }
    #[cfg(unix)]
    #[test]
    fn missing_key_stays_untouched_and_new_profile_is_only_a_choice() {
        use std::os::unix::fs::DirBuilderExt;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let parent =
            std::env::temp_dir().join(format!("sedge-profile-test-{}-{stamp}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&parent).unwrap();
        struct RemoveFixture(PathBuf);
        impl Drop for RemoveFixture {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = RemoveFixture(parent.clone());
        let old = parent.join("sedge");
        let db = old.join("database");
        fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(&db)
            .unwrap();
        fs::write(db.join("legacy-data"), b"keep this legacy profile").unwrap();
        assert!(telegram_core::select_local_profile(&old, DcMode::Production, false).is_err());
        assert!(telegram_core::select_local_profile(&old, DcMode::Production, true).is_err());
        let alternative = path(
            &old,
            separate(&old, DcMode::Production).unwrap(),
            DcMode::Production,
        );
        assert_ne!(alternative, old);
        assert!(
            telegram_core::select_local_profile(&alternative, DcMode::Production, true).is_ok()
        );
        assert!(
            !alternative.exists(),
            "choosing and inspecting a separate profile must not create it"
        );
        assert!(!old.join("database.key").exists());
        assert_eq!(
            fs::read(db.join("legacy-data")).unwrap(),
            b"keep this legacy profile"
        );
    }
}
