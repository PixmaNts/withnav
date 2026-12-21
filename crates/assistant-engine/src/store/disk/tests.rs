use super::*;
use std::{path::PathBuf, sync::Mutex};

struct FakeProbe {
    observed: Mutex<Vec<PathBuf>>,
    result: io::Result<DiskSample>,
}

impl DiskProbe for FakeProbe {
    fn sample(&self, database: &Path) -> io::Result<DiskSample> {
        self.observed.lock().unwrap().push(database.to_owned());
        match &self.result {
            Ok(sample) => Ok(*sample),
            Err(error) => Err(io::Error::new(error.kind(), error.to_string())),
        }
    }
}

#[test]
fn disk_floor_threshold_matrix() {
    let database = Path::new("/fixture/engine.db");
    let cases = [
        (0, 0, 500_000_000, false),
        (1, 499_999_999, 500_000_000, false),
        (1, 500_000_000, 500_000_000, true),
        (166_666_666, 500_000_000, 500_000_000, true),
        (166_666_667, 500_000_000, 500_000_001, false),
        (166_666_667, 500_000_001, 500_000_001, true),
        (1_000_000_000, 2_999_999_999, 3_000_000_000, false),
        (1_000_000_000, 3_000_000_000, 3_000_000_000, true),
        (u64::MAX, u64::MAX, u128::from(u64::MAX) * 3, false),
    ];
    for (database_bytes, available_bytes, expected, sufficient) in cases {
        let sample = DiskSample {
            database_bytes,
            available_bytes,
        };
        let fake = FakeProbe {
            observed: Mutex::new(Vec::new()),
            result: Ok(sample),
        };
        let decision = DiskFloor::check(&fake, database);
        assert_eq!(
            decision.is_sufficient(),
            sufficient,
            "database={database_bytes}, free={available_bytes}"
        );
        match decision {
            DiskFloor::Sufficient {
                sample: got,
                required_bytes,
            } => {
                assert!(sufficient);
                assert_eq!((got, required_bytes), (sample, expected));
            }
            DiskFloor::Below {
                sample: got,
                required_bytes,
            } => {
                assert!(!sufficient);
                assert_eq!((got, required_bytes), (sample, expected));
            }
            DiskFloor::Unavailable(error) => panic!("unexpected probe error: {error}"),
        }
        assert_eq!(&*fake.observed.lock().unwrap(), &[database.to_owned()]);
    }
}

#[test]
fn probe_failure_is_not_sufficient_space() {
    let fake = FakeProbe {
        observed: Mutex::new(Vec::new()),
        result: Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "no measurement",
        )),
    };
    let decision = DiskFloor::check(&fake, Path::new("engine.db"));
    assert!(!decision.is_sufficient());
    assert!(
        matches!(decision, DiskFloor::Unavailable(error) if error.kind() == io::ErrorKind::PermissionDenied)
    );
    assert_eq!(fake.observed.lock().unwrap().len(), 1);
}
