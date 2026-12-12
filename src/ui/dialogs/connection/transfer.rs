use std::{fs::File, io, path::Path};

use serde::{Deserialize, Serialize};

use crate::{oracle::Profile, workspace};

const FORMAT: &str = "sqltools-connections";
const VERSION: u32 = 1;

#[derive(Deserialize, Serialize)]
struct Archive {
    format: String,
    version: u32,
    profiles: Vec<Profile>,
}

pub(in crate::ui::dialogs) fn write(path: &Path, profiles: &[Profile]) -> io::Result<()> {
    workspace::save_json(
        path,
        &Archive {
            format: FORMAT.into(),
            version: VERSION,
            profiles: profiles.to_vec(),
        },
    )
}

pub(in crate::ui::dialogs) fn read(path: &Path) -> io::Result<Vec<Profile>> {
    let invalid = |message| io::Error::new(io::ErrorKind::InvalidData, message);
    let archive: Archive =
        serde_json::from_reader(io::BufReader::new(File::open(path)?)).map_err(|error| {
            error
                .io_error_kind()
                .map(io::Error::from)
                .unwrap_or_else(|| invalid("Choose a valid SQLTools connections JSON file."))
        })?;
    if archive.format != FORMAT || archive.version != VERSION {
        return Err(invalid(
            "This SQLTools connections file format is unsupported.",
        ));
    }
    if archive
        .profiles
        .iter()
        .any(|profile| profile.name.trim().is_empty())
    {
        return Err(invalid("Every connection in the file must have a tag."));
    }
    Ok(archive.profiles)
}

pub(in crate::ui::dialogs) fn merge(existing: &mut Vec<Profile>, incoming: Vec<Profile>) -> usize {
    let previous_count = existing.len();
    for mut profile in incoming {
        let base = profile.name.clone();
        let mut suffix = 2;
        while let Some(saved) = existing.iter().find(|saved| saved.name == profile.name) {
            if *saved == profile {
                break;
            }
            profile.name = format!("{base} ({suffix})");
            suffix += 1;
        }
        if !existing.contains(&profile) {
            existing.push(profile);
        }
    }
    existing.sort_by(|left, right| left.name.cmp(&right.name));
    existing.len() - previous_count
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oracle::{Role, Target};

    #[test]
    fn round_trips_connection_options_without_vault_entries() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("connections.json");
        std::fs::write(&file, "previous export").unwrap();
        let profile = Profile {
            name: "Lab".into(),
            username: "TEST_USER".into(),
            host: "localhost".into(),
            port: 1522,
            database: "LAB".into(),
            target: Target::Tns,
            role: Role::Sysoper,
            tcps: true,
            tns_admin: "/test/net".into(),
            wallet: "/test/wallet".into(),
            read_only: true,
            autocommit: true,
        };
        write(&file, std::slice::from_ref(&profile)).unwrap();
        assert!(read(&file).unwrap() == [profile]);
        let exported = std::fs::read_to_string(&file).unwrap();
        assert!(!exported.contains("password"));
    }

    #[test]
    fn preserves_existing_profiles_and_skips_repeated_imports() {
        let original = Profile {
            name: "Lab".into(),
            ..Profile::default()
        };
        let incoming = Profile {
            port: 1522,
            ..original.clone()
        };
        let mut existing = vec![original.clone()];
        assert_eq!(
            merge(&mut existing, vec![original.clone(), incoming.clone()]),
            1
        );
        assert_eq!(existing[1].name, "Lab (2)");
        assert_eq!(existing[1].port, 1522);
        assert_eq!(merge(&mut existing, vec![incoming]), 0);
        assert!(existing[0] == original);
    }

    #[test]
    fn rejects_unknown_archive_versions() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(
            file.path(),
            r#"{"format":"sqltools-connections","version":2,"profiles":[]}"#,
        )
        .unwrap();
        assert_eq!(
            read(file.path()).err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );
    }
}
