//! Runs the bodies of the two stream fuzz targets over their seeds and over random mutations of
//! them, so that they are exercised on every platform, without `libFuzzer`.

#[path = "../../../fuzz/fuzz_targets/shared/demux.rs"]
mod demux;
#[path = "../../../fuzz/fuzz_targets/shared/plan.rs"]
mod plan;

use std::path::Path;

use proptest::prelude::*;

fn seeds(target: &str) -> Vec<(String, Vec<u8>)> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/seeds")
        .join(target);
    let mut out: Vec<(String, Vec<u8>)> = std::fs::read_dir(folder)
        .expect("seed folder")
        .map(|entry| {
            let entry = entry.expect("seed entry");
            let name = entry.file_name().to_string_lossy().into_owned();
            (name, std::fs::read(entry.path()).expect("seed"))
        })
        .collect();
    out.sort();
    assert_ne!(out.len(), 0);
    out
}

#[test]
fn seeds_replay_cleanly() {
    for (_, data) in seeds("fuzz_hls_segment_plan") {
        plan::run(&data);
    }
    for (_, data) in seeds("fuzz_mp4_fmp4_demux") {
        demux::run(&data);
    }
}

/// Byte edits, a truncation and a duplicated block: the changes a mutating fuzzer makes first.
fn mutate(mut data: Vec<u8>, edits: &[(usize, u8)], cut: usize, repeat: (usize, usize)) -> Vec<u8> {
    for &(at, value) in edits {
        if let Some(byte) = data.len().checked_sub(1).map(|_| at % data.len()) {
            data[byte] = value;
        }
    }
    let start = repeat.0 % (data.len() + 1);
    let end = (start + repeat.1 % 256).min(data.len());
    let block = data[start..end].to_vec();
    data.splice(start..start, block);
    data.truncate(data.len().saturating_sub(cut % 8));
    data
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn mutated_seeds_stay_within_limits(
        which in any::<prop::sample::Index>(),
        edits in proptest::collection::vec((any::<usize>(), any::<u8>()), 0..8),
        cut in any::<usize>(),
        repeat in (any::<usize>(), any::<usize>()),
    ) {
        let planner = seeds("fuzz_hls_segment_plan");
        plan::run(&mutate(which.get(&planner).1.clone(), &edits, cut, repeat));
        let demuxer = seeds("fuzz_mp4_fmp4_demux");
        // The first byte picks the input kind; keep it.
        let seed = &which.get(&demuxer).1;
        let mut input = seed[..1].to_vec();
        input.extend(mutate(seed[1..].to_vec(), &edits, cut, repeat));
        demux::run(&input);
    }
}
