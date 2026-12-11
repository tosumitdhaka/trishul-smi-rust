#![no_main]

use std::collections::BTreeMap;

use libfuzzer_sys::fuzz_target;
use trishul_smi::parser::lexer::decode_bytes_lossy;
use trishul_smi::{CompilerConfig, FetchedMib, MibReader, MibResolver, TrishulError};

struct FuzzReader {
    modules: BTreeMap<String, FetchedMib>,
}

impl MibReader for FuzzReader {
    fn fetch(&self, mib_name: &str) -> Result<FetchedMib, TrishulError> {
        self.modules
            .get(mib_name)
            .cloned()
            .ok_or_else(|| TrishulError::MibNotFound {
                name: mib_name.to_owned(),
                searched: vec!["fuzz".to_owned()],
            })
    }

    fn source_name(&self) -> &'static str {
        "FuzzReader"
    }
}

fuzz_target!(|data: &[u8]| {
    let decoded = decode_bytes_lossy(data).into_owned();
    let mut modules = BTreeMap::new();
    modules.insert(
        "FUZZ-MIB".to_owned(),
        FetchedMib {
            content: decoded,
            source_path: None,
            origin: "fuzz".to_owned(),
            declared_name: Some("FUZZ-MIB".to_owned()),
            fingerprint: format!("fuzz:{}", data.len()),
            is_local_file: false,
        },
    );
    let reader = FuzzReader { modules };
    let config = CompilerConfig {
        cache_dir: None,
        jobs: Some(1),
        ..CompilerConfig::default()
    };
    let resolver = MibResolver::new(&reader, &config);
    let _ = resolver.resolve(&["FUZZ-MIB"]);
});
