#![cfg(feature = "incremental-v2")]
//! Review and reconstruction bases written by an earlier build are not read: a review
//! that is handed them rebuilds from the source file and gives what a review without bases gives.

use chronicle_chrono_kernel_wasm::pipeline_v2::{
    select_persisted_review_base, IncrementalPipelineV2Engine, PersistedReviewBaseSelection,
    PipelineV2OptionsJson, PipelineV2SupportFiles,
};
use sha2::{Digest, Sha256};

const CSV: &[u8] = include_bytes!("fixtures/v20-v26-bases/usage.csv");
const OPTIONS: &str = include_str!("fixtures/v20-v26-bases/options.json");
const REVIEW_BASE: &[u8] = include_bytes!("fixtures/v20-v26-bases/review-base.bin");
const RECONSTRUCTION_BASE: &[u8] =
    include_bytes!("fixtures/v20-v26-bases/reconstruction-base.bin");

#[test]
fn bases_written_by_an_earlier_build_are_rebuilt_from_the_source_file() {
    assert_eq!(
        &REVIEW_BASE[..8],
        b"CHRRB020",
        "the fixture is the v20 review-base format"
    );
    assert_eq!(
        &RECONSTRUCTION_BASE[..8],
        b"CHRRX026",
        "the fixture is the v26 reconstruction-base format"
    );
    let options = serde_json::from_str::<PipelineV2OptionsJson>(OPTIONS)
        .expect("the replay options parse")
        .into_pipeline_options();
    let input_sha256 = format!("sha256:{}", hex::encode(Sha256::digest(CSV)));

    let selection = select_persisted_review_base(
        &input_sha256,
        REVIEW_BASE,
        RECONSTRUCTION_BASE,
        &options,
        PipelineV2SupportFiles::default(),
    )
    .expect("an earlier build's bases are a miss, not an error");
    assert_eq!(selection, PersistedReviewBaseSelection::None);

    let with_old_bases = IncrementalPipelineV2Engine::default()
        .execute_review_with_bases(
            CSV,
            REVIEW_BASE,
            RECONSTRUCTION_BASE,
            &options,
            PipelineV2SupportFiles::default(),
        )
        .expect("a review handed an earlier build's bases rebuilds from the source file");
    let without_bases = IncrementalPipelineV2Engine::default()
        .execute_review(CSV, &options, PipelineV2SupportFiles::default())
        .expect("a review without bases");
    assert_eq!(
        with_old_bases.result.review_summary_json_bytes.to_vec(),
        without_bases.result.review_summary_json_bytes.to_vec()
    );
    assert_eq!(
        with_old_bases.result.app_csv_bytes.to_vec(),
        without_bases.result.app_csv_bytes.to_vec()
    );
    assert_eq!(
        with_old_bases.result.cleaning_counts,
        without_bases.result.cleaning_counts
    );
}
