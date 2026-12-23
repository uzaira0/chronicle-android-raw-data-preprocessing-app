use chrono::Timelike;
use crate::pipeline_v2::{
    ACTIVITY_PAUSED, ACTIVITY_RESUMED, AHashMap, attribution, AHashSet, AMAZON_APPS, Arc, BTreeMap, BTreeSet,
    CsvReader, Datelike, HashMap, LocalDateMemo, RawRow, ReadFieldResult, Row, RowCountReport,
    EpisodeTiming, RowData, RowEpisodeTiming, SharedString, SharedStringPool, SourceDataRows, TimelineKey, TimezoneSelection, phone_timeline, phone_timeline_key, Tz,
    ecma_round_fixed_f64, empty_codebook_fields, empty_lineage_searches,
    parse_chronicle_timestamp_ns, parse_csv_to_records_with_physical_rows, source, ts_to_local,
    weekday_chronicle,
};

/// Return the nonblank `(study_id, participant_id)` identities produced by the
/// exact raw CSV decoder used by execution. A person is a participant within a
/// study: two studies may both enroll a "P01". In a file with at most one
/// nonblank study, blank study cells belong to that study, so such a file keys
/// exactly as many participants as it holds. This deliberately stays a
/// Rust-only helper: the runtime uses it to mint batch-scoped opaque inspection
/// tokens, while literal identifiers never cross the WASM/browser boundary.
pub fn canonical_raw_participant_keys(csv_bytes: &[u8]) -> BTreeSet<(String, String)> {
    let rows = source::decode_source_records(csv_bytes);
    let studies = rows
        .iter()
        .filter(|row| !row.study_id.is_empty())
        .map(|row| row.study_id.as_str())
        .collect::<BTreeSet<_>>();
    let only_study = match studies.len() {
        1 => studies.first().map(|study| study.to_string()),
        _ => None,
    };
    rows.iter()
        .filter(|row| !row.participant_id.is_empty())
        .map(|row| {
            let study = match &only_study {
                Some(study) if row.study_id.is_empty() => study.clone(),
                _ => row.study_id.to_string(),
            };
            (study, row.participant_id.to_string())
        })
        .collect()
}

/// Return the nonblank participant identities from the execution decoder.
/// Source-qualified adapters keep their existing participant-only boundary.
pub fn canonical_raw_participant_ids(csv_bytes: &[u8]) -> BTreeSet<String> {
    source::decode_source_records(csv_bytes)
        .into_iter()
        .filter_map(|row| (!row.participant_id.is_empty()).then(|| row.participant_id.to_string()))
        .collect()
}

/// Walk a raw export's records with the study each one belongs to, exactly as
/// the execution decoder reads `study_id`: headers are trimmed and lose a
/// byte-order mark, the last duplicate header wins (the decoder maps names
/// through a HashMap), a short record has none, and the
/// value is trimmed. The header record comes first, untouched, with no study.
pub(crate) fn for_each_record_study(
    csv_bytes: &[u8],
    mut on_record: impl FnMut(Option<&str>, &csv::ByteRecord) -> Result<(), String>,
) -> Result<(), String> {
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(csv_bytes);
    let mut records = reader.byte_records();
    let Some(header) = records.next().transpose().map_err(|error| error.to_string())? else {
        return Ok(());
    };
    let column = header
        .iter()
        .rposition(|name| String::from_utf8_lossy(name).trim().trim_start_matches('\u{feff}') == "study_id");
    on_record(None, &header)?;
    for record in records {
        let record = record.map_err(|error| error.to_string())?;
        let study = column
            .and_then(|index| record.get(index))
            .map(String::from_utf8_lossy)
            .unwrap_or_default();
        on_record(Some(study.trim()), &record)?;
    }
    Ok(())
}

/// The studies a mixed raw export is split into before processing, sorted.
/// Empty unless there are at least two distinct nonblank study IDs, so a
/// single-study file (blank cells included) is never split. Each part is then
/// processed as its own file, which keys every grouping in the pipeline by
/// study and participant without a second code path.
pub(crate) fn raw_study_ids_to_split(csv_bytes: &[u8]) -> Vec<String> {
    let mut studies = BTreeSet::new();
    // A malformed file is left whole; inspection reports what is wrong with it.
    let scanned = for_each_record_study(csv_bytes, |study, _| {
        if let Some(study) = study.filter(|study| !studies.contains(*study)) {
            studies.insert(study.to_string());
        }
        Ok(())
    });
    let blank = studies.remove("");
    if scanned.is_err() || studies.len() < 2 {
        return Vec::new();
    }
    // ponytail: blank-study rows in a mixed file become their own part; there
    // is no study to attach them to. Attribute them if exports ever carry them.
    if blank {
        studies.insert(String::new());
    }
    studies.into_iter().collect()
}

/// Split a raw export that mixes studies into one part per study: the header
/// plus that study's records, all columns and source order kept. Empty for a
/// single-study file, and for a file the CSV reader cannot walk (inspection
/// then reports it whole). One scan decides; one more pass writes every part.
pub fn split_raw_by_study(csv_bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut writers = raw_study_ids_to_split(csv_bytes)
        .into_iter()
        .map(|study| {
            let writer = csv::WriterBuilder::new()
                .flexible(true)
                .from_writer(Vec::new());
            (study, writer)
        })
        .collect::<BTreeMap<_, _>>();
    if writers.is_empty() {
        return Vec::new();
    }
    let written = for_each_record_study(csv_bytes, |study, record| {
        let targets: Vec<&mut csv::Writer<Vec<u8>>> = match study {
            None => writers.values_mut().collect(),
            Some(study) => writers.get_mut(study).into_iter().collect(),
        };
        for writer in targets {
            writer
                .write_byte_record(record)
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    });
    if written.is_err() {
        return Vec::new();
    }
    writers
        .into_iter()
        .map(|(study, writer)| writer.into_inner().ok().map(|bytes| (study, bytes)))
        .collect::<Option<_>>()
        .unwrap_or_default()
}

pub(crate) fn populate_time_columns(row: &mut Row, tz: Tz, date_memo: &mut LocalDateMemo) {
    let local = ts_to_local(row.event_timestamp_ns, tz);
    let data = row.edit_temporal();
    *data.date = date_memo.date_string(local.year(), local.month(), local.day());
    let day = weekday_chronicle(local.weekday());
    *data.day = day;
    *data.weekday_mf = if (2..=6).contains(&day) { 1 } else { 0 };
    *data.weekday_mth = if (2..=5).contains(&day) { 1 } else { 0 };
    *data.weekday_su_th = if day == 1 || (2..=5).contains(&day) {
        1
    } else {
        0
    };
    *data.hour = local.hour() as u8;
    *data.quarter = ((local.month() as u8 - 1) / 3) + 1;
}

/// Discover normalized IANA timezones through the Rust ingest boundary. Empty
/// timezone cells use the product's UTC default; rows without an event
/// timestamp are ignored exactly as they are by preprocessing.
pub fn discover_timezones_v2_native(csv_bytes: &[u8]) -> Result<Vec<String>, String> {
    let mut timezones = BTreeSet::new();
    // PHI safety: raw cell values must never enter error strings surfaced to
    // the UI/console — report the 1-based data-row position instead. The
    // physical data-row number counts every data record in the file (including
    // all-empty skipped records) so it matches the row the incremental
    // executor reports for the same cell.
    for (data_row, record) in parse_csv_to_records_with_physical_rows(csv_bytes) {
        let timestamp = record
            .get("event_timestamp")
            .map(|value| value.trim())
            .unwrap_or_default();
        if timestamp.is_empty() {
            continue;
        }
        parse_chronicle_timestamp_ns(timestamp)
            .ok_or_else(|| format!("Invalid event_timestamp at data row {data_row}"))?;
        let timezone = record
            .get("timezone")
            .map(|value| value.trim())
            .filter(|value| !value.is_empty() && *value != "None")
            .unwrap_or("UTC");
        timezone
            .parse::<Tz>()
            .map_err(|_| format!("invalid timezone value at data row {data_row}"))?;
        timezones.insert(timezone.to_string());
    }
    Ok(timezones.into_iter().collect())
}

pub(crate) fn normalize_interaction_type_local(s: &str) -> &str {
    crate::normalize_interaction_type(s)
}

/// A Chronicle producer identity for one raw data row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ProducerIdentity {
    /// The phone-assigned receipt (`client_event_id`); empty when absent.
    pub(crate) client_event_id: SharedString,
    /// `uncertain_reread` as exported: `Some(false)` when the phone proved the
    /// row was read after its cursor, `Some(true)` when it could not, `None`
    /// for legacy rows and exports without the column.
    pub(crate) uncertain_reread: Option<bool>,
    /// The captured Android component (`activity_class`); empty when absent.
    pub(crate) activity_class: SharedString,
    /// The captured event's exported cells, untouched (see `RawRow::captured`).
    pub(crate) captured: SharedString,
}

/// Producer identities by one-based raw data row, for rows that carry a
/// receipt or an activity class. Empty for exports without those columns.
pub(crate) type ProducerIdentities = AHashMap<u32, ProducerIdentity>;

pub(crate) fn producer_identities(raw_rows: &[RawRow]) -> ProducerIdentities {
    raw_rows
        .iter()
        .filter(|raw| !raw.client_event_id.is_empty() || !raw.activity_class.is_empty())
        .map(|raw| {
            (
                raw.source_data_row,
                ProducerIdentity {
                    client_event_id: raw.client_event_id.clone(),
                    uncertain_reread: raw.uncertain_reread,
                    activity_class: raw.activity_class.clone(),
                    captured: raw.captured.clone(),
                },
            )
        })
        .collect()
}

fn parse_csv_boolean(value: &str) -> Option<bool> {
    match value.trim() {
        "true" | "t" | "TRUE" | "True" | "1" => Some(true),
        "false" | "f" | "FALSE" | "False" | "0" => Some(false),
        _ => None,
    }
}

/// What exact-row deduplication found about Chronicle's producer identity.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ProducerIdentityReport {
    /// Pairs of one-based data rows that share study, participant, device and
    /// receipt but record different captured events; both rows are kept.
    pub(crate) receipt_conflicts: Vec<(u32, u32)>,
    /// Kept rows that share study, participant, device and receipt with a kept
    /// row recording a different captured event (every row of each pair above,
    /// counted once).
    pub(crate) receipt_conflict_rows: u32,
    /// Kept rows every copy of which the phone marked as possibly re-read
    /// (`uncertain_reread = true`): no certain or legacy row is known to record
    /// the same occurrence.
    pub(crate) uncertain_rows_kept: u32,
}

/// Rows kept by exact-row deduplication, with its producer-identity report.
pub(crate) struct ExactRowDeduplication {
    pub(crate) rows: Vec<Row>,
    pub(crate) report: ProducerIdentityReport,
}

/// The captured event of one row: what two copies of one receipt must agree
/// on, and what an uncertain row must match to join another receipt. The
/// instant is compared as an instant; every other captured cell exactly as
/// exported (`RawRow::captured`).
type CapturedEvent = (SharedString, SharedString, SharedString, i64, SharedString);

/// How the copies of one captured event under one receipt describe it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ReceiptCertainty {
    /// Some copy says `uncertain_reread = false`: never merged into another.
    Certain,
    /// Every copy says `true`: it may repeat an earlier poll's event.
    Uncertain,
    /// The flag is missing (legacy rows): kept, and a possible original for
    /// an uncertain reread.
    Unmarked,
}

/// Coalesce rows that record the same occurrence, merging their lineage into
/// the kept row. Chronicle's server keeps one usage row per (study,
/// participant, enrolled device, receipt), so, for rows that carry a device
/// and a receipt:
/// - copies of one (study, participant, device, receipt) that record the same
///   captured event (the instant, and event type, recorded zone, interaction
///   type, package, label, username and activity class exactly as exported)
///   are one occurrence, a retransmission or an overlapping download; copies
///   that disagree on any of those are all kept and reported;
/// - an occurrence with any copy marked `uncertain_reread = false` is certain
///   and always kept, represented by its first certain copy; certainty belongs
///   to the captured event, not to the receipt;
/// - an occurrence whose copies are all marked `true` may repeat an event an
///   earlier poll stored. It joins a certain or unmarked occurrence of the same
///   study, participant and device with an identical captured event only when
///   that pairing is the only one possible: exactly one such original and one
///   such uncertain occurrence, and the uncertain receipt itself has no
///   conflict. Otherwise every uncertain occurrence is kept.
///
/// Rows without a device or a receipt keep the event-key rule among
/// themselves: the rows of one study, participant, device, timestamp,
/// interaction type and package are one, represented by the row with the
/// smallest receipt, then the smallest captured cells, then the earliest row.
/// The result does not depend on the order of the rows.
pub(crate) fn deduplicate_exact_rows_with_report(
    rows: Vec<Row>,
    identities: &ProducerIdentities,
) -> ExactRowDeduplication {
    let (representative, report) = plan_exact_row_deduplication(&rows, identities);
    let mut slot = vec![usize::MAX; rows.len()];
    let mut out: Vec<Row> = Vec::with_capacity(rows.len());
    let mut merges = Vec::new();
    for (index, row) in rows.into_iter().enumerate() {
        if representative[index] == index {
            slot[index] = out.len();
            out.push(row);
        } else {
            merges.push((representative[index], row));
        }
    }
    for (target, row) in merges {
        out[slot[target]].source_data_rows.merge(&row.source_data_rows);
    }
    ExactRowDeduplication { rows: out, report }
}

/// The producer-identity report of exact-row deduplication over `rows`,
/// without building the kept rows; empty when deduplication is off.
pub(crate) fn producer_identity_report(
    rows: &[Row],
    enabled: bool,
    identities: &ProducerIdentities,
) -> ProducerIdentityReport {
    if enabled {
        plan_exact_row_deduplication(rows, identities).1
    } else {
        ProducerIdentityReport::default()
    }
}

/// Each row's representative (an input index; a kept row represents itself)
/// under the rule of [`deduplicate_exact_rows_with_report`], and the report.
fn plan_exact_row_deduplication(
    rows: &[Row],
    identities: &ProducerIdentities,
) -> (Vec<usize>, ProducerIdentityReport) {
    type ReceiptKey = (SharedString, SharedString, SharedString, SharedString);
    type EventKey = (SharedString, SharedString, SharedString, i64, SharedString, SharedString);
    let unknown = ProducerIdentity::default();
    let identity_of = |row: &Row| {
        row.source_data_rows
            .iter()
            .next()
            .and_then(|source_row| identities.get(&source_row))
            .unwrap_or(&unknown)
    };
    let captured_event = |row: &Row| -> CapturedEvent {
        (
            row.study_id.clone(),
            row.participant_id.clone(),
            row.random_device_id.clone(),
            row.event_timestamp_ns,
            identity_of(row).captured.clone(),
        )
    };
    let first_source_row = |row: &Row| row.source_data_rows.iter().next().unwrap_or_default();

    // Each row's representative, an input index. Receipt copies are grouped
    // first, whole, so no copy is matched before its receipt is resolved.
    let mut representative: Vec<usize> = (0..rows.len()).collect();
    let mut receipt_groups = AHashMap::<ReceiptKey, usize>::new();
    let mut receipt_members: Vec<Vec<usize>> = Vec::new();
    let mut event_key_groups = AHashMap::<EventKey, Vec<usize>>::new();
    for (index, row) in rows.iter().enumerate() {
        let identity = identity_of(row);
        if row.random_device_id.is_empty() || identity.client_event_id.is_empty() {
            let key = (
                row.study_id.clone(),
                row.participant_id.clone(),
                row.random_device_id.clone(),
                row.event_timestamp_ns,
                row.interaction_type.clone(),
                row.app_package_name.clone(),
            );
            event_key_groups.entry(key).or_default().push(index);
            continue;
        }
        let key = (
            row.study_id.clone(),
            row.participant_id.clone(),
            row.random_device_id.clone(),
            identity.client_event_id.clone(),
        );
        let group = *receipt_groups.entry(key).or_insert_with(|| {
            receipt_members.push(Vec::new());
            receipt_members.len() - 1
        });
        receipt_members[group].push(index);
    }
    // Device-less rows: one row per event key, chosen by content, not order.
    for members in event_key_groups.values() {
        let kept = *members
            .iter()
            .min_by(|&&left, &&right| {
                let (left_identity, right_identity) = (identity_of(&rows[left]), identity_of(&rows[right]));
                left_identity
                    .client_event_id
                    .as_str()
                    .cmp(right_identity.client_event_id.as_str())
                    .then_with(|| left_identity.captured.as_str().cmp(right_identity.captured.as_str()))
                    .then_with(|| rows[left].application_label.as_str().cmp(rows[right].application_label.as_str()))
                    .then_with(|| rows[left].username.as_str().cmp(rows[right].username.as_str()))
                    .then(left.cmp(&right))
            })
            .expect("an event-key group has a row");
        for &index in members {
            representative[index] = kept;
        }
    }

    // Split each receipt into its captured events; each event is one
    // occurrence whose certainty comes from its own copies.
    let mut occurrences: Vec<(usize, ReceiptCertainty, CapturedEvent)> = Vec::new();
    let mut conflicting_receipts: Vec<Vec<usize>> = Vec::new();
    for members in &receipt_members {
        let mut events: Vec<(CapturedEvent, Vec<usize>)> = Vec::new();
        for &index in members {
            let event = captured_event(&rows[index]);
            match events.iter_mut().find(|(known, _)| *known == event) {
                Some((_, copies)) => copies.push(index),
                None => events.push((event, vec![index])),
            }
        }
        let mut kept_events = Vec::with_capacity(events.len());
        for (event, copies) in events {
            let flags = || copies.iter().map(|&index| identity_of(&rows[index]).uncertain_reread);
            let certainty = if flags().any(|flag| flag == Some(false)) {
                ReceiptCertainty::Certain
            } else if flags().all(|flag| flag == Some(true)) {
                ReceiptCertainty::Uncertain
            } else {
                ReceiptCertainty::Unmarked
            };
            let kept = copies
                .iter()
                .copied()
                .find(|&index| identity_of(&rows[index]).uncertain_reread == Some(false))
                .unwrap_or(copies[0]);
            for &index in &copies {
                representative[index] = kept;
            }
            kept_events.push(kept);
            occurrences.push((kept, certainty, event));
        }
        if kept_events.len() > 1 {
            conflicting_receipts.push(kept_events);
        }
    }

    // An uncertain occurrence joins an original (a certain or unmarked
    // occurrence with an identical captured event) only when the pairing is
    // the only one: one original and one uncertain occurrence of that event.
    let mut by_event = AHashMap::<&CapturedEvent, (Vec<usize>, Vec<usize>)>::new();
    for (kept, certainty, event) in &occurrences {
        let (originals, uncertain) = by_event.entry(event).or_default();
        if *certainty == ReceiptCertainty::Uncertain {
            uncertain.push(*kept);
        } else {
            originals.push(*kept);
        }
    }
    // A conflicting receipt must keep its own evidence. Count every
    // occurrence when checking uniqueness, even one we cannot merge.
    let conflict_rows: AHashSet<usize> = conflicting_receipts.iter().flatten().copied().collect();
    let mut joined = AHashMap::<usize, usize>::new();
    for (originals, uncertain) in by_event.values() {
        if let ([original], [single]) = (originals.as_slice(), uncertain.as_slice()) {
            if conflict_rows.contains(single) {
                continue;
            }
            joined.insert(*single, *original);
        }
    }
    if !joined.is_empty() {
        for target in &mut representative {
            if let Some(&original) = joined.get(target) {
                *target = original;
            }
        }
    }

    // The report reads the result: kept rows and the flags of what they hold.
    let mut report = ProducerIdentityReport::default();
    for mut kept in conflicting_receipts {
        kept.sort_unstable();
        for &other in kept.iter().skip(1) {
            report
                .receipt_conflicts
                .push((first_source_row(&rows[kept[0]]), first_source_row(&rows[other])));
        }
    }
    report.receipt_conflicts.sort_unstable();
    report.receipt_conflict_rows = conflict_rows.len() as u32;
    let mut all_uncertain = AHashMap::<usize, bool>::new();
    for (index, &target) in representative.iter().enumerate() {
        let uncertain = identity_of(&rows[index]).uncertain_reread == Some(true);
        let entry = all_uncertain.entry(target).or_insert(true);
        *entry &= uncertain;
    }
    report.uncertain_rows_kept = all_uncertain.values().filter(|&&uncertain| uncertain).count() as u32;
    (representative, report)
}

/// Rows sharing one instant on one phone, counted as the rows beyond the
/// first of each (phone timeline, instant); see [`phone_timeline`].
pub(crate) fn count_duplicate_groups(rows: &[Row]) -> u32 {
    let mut counts = BTreeMap::<((&str, &str, &str), i64), u32>::new();
    for row in rows {
        *counts
            .entry((phone_timeline(row), row.event_timestamp_ns))
            .or_default() += 1;
    }
    counts.values().map(|count| count.saturating_sub(1)).sum()
}

pub(crate) fn duplicate_priority(it: &str, stop_types: &AHashSet<&str>) -> u8 {
    let normalized = if it == "Screen Non-interactive" {
        "Screen Non-Interactive"
    } else {
        it
    };
    if normalized == "Activity Resumed" {
        return 0;
    }
    if stop_types.contains(normalized) {
        return 2;
    }
    1
}

/// Order rows that share an instant on one phone by event precedence: a
/// resume first, then other events, then the configured stops, keeping the
/// incoming order among equals. Timestamps stay as captured; the order is
/// carried by `Row::index`, which every later stage sorts on after the
/// timestamp, so the indices of each same-instant run are reassigned in the
/// new order. Only rows of one study, participant and device are reordered
/// against each other: another phone's row keeps its place in the run.
pub(crate) fn order_duplicate_timestamps(
    mut rows: Vec<Row>,
    same_app_stop_types: &[String],
    other_stop_types: &[String],
    identities: &ProducerIdentities,
) -> Vec<Row> {
    if rows.len() <= 1 {
        return rows;
    }
    let mut stop_types: AHashSet<&str> = AHashSet::new();
    for v in same_app_stop_types {
        stop_types.insert(v.as_str());
    }
    for v in other_stop_types {
        stop_types.insert(v.as_str());
    }
    // Equal instants of one phone with equal precedence are ordered by the
    // phone's receipt and then the captured cells, so the order does not
    // depend on how the rows arrived. Rows with neither keep the incoming
    // order (stable sorts throughout).
    let receipt = |row: &Row| -> (&str, &str) {
        row.source_data_rows
            .iter()
            .filter_map(|source_row| identities.get(&source_row))
            // Merged provenance is ordered by file position. The original
            // receipt orders the event even if its reread arrived first.
            // Device-less events retain the smallest-receipt rule.
            .min_by_key(|identity| (
                !row.random_device_id.is_empty() && identity.uncertain_reread == Some(true),
                identity.client_event_id.as_str(),
                identity.captured.as_str(),
            ))
            .map_or(("", ""), |identity| (identity.client_event_id.as_str(), identity.captured.as_str()))
    };
    rows.sort_by_key(|row| row.event_timestamp_ns);
    let mut start = 0;
    while start < rows.len() {
        let instant = rows[start].event_timestamp_ns;
        let end = start
            + rows[start..]
                .iter()
                .take_while(|row| row.event_timestamp_ns == instant)
                .count();
        if end - start > 1 {
            let run = &mut rows[start..end];
            let mut phones = AHashMap::<(&str, &str, &str), usize>::new();
            let mut positions_by_phone: Vec<Vec<usize>> = Vec::new();
            for (position, row) in run.iter().enumerate() {
                let phone = phone_timeline(row);
                let slot = *phones.entry(phone).or_insert_with(|| {
                    positions_by_phone.push(Vec::new());
                    positions_by_phone.len() - 1
                });
                positions_by_phone[slot].push(position);
            }
            let mut placement: Vec<usize> = (0..run.len()).collect();
            for positions in &positions_by_phone {
                let mut ordered = positions.clone();
                ordered.sort_by(|&left, &right| {
                    duplicate_priority(&run[left].interaction_type, &stop_types)
                        .cmp(&duplicate_priority(&run[right].interaction_type, &stop_types))
                        .then_with(|| receipt(&run[left]).cmp(&receipt(&run[right])))
                });
                for (slot, position) in positions.iter().zip(ordered) {
                    placement[*slot] = position;
                }
            }
            let mut indices: Vec<usize> = run.iter().map(|row| row.index).collect();
            indices.sort_unstable();
            let ordered: Vec<Row> = placement.iter().map(|&position| run[position].clone()).collect();
            for ((target, mut row), index) in run.iter_mut().zip(ordered).zip(indices) {
                if row.index != index {
                    *row.edit_identity().index = index;
                }
                *target = row;
            }
        }
        start = end;
    }
    rows
}

/// Hours since the previous event of the same phone timeline (study,
/// participant, device): a gap is a phone's silence, so another phone's events
/// do not shorten it.
pub(crate) fn derive_time_gap_evidence(mut rows: Vec<Row>) -> Vec<Row> {
    let mut previous_by_timeline = AHashMap::<TimelineKey, i64>::new();
    for row in &mut rows {
        let event_timestamp_ns = row.event_timestamp_ns;
        let final_v = if let Some(previous_timestamp_ns) =
            previous_by_timeline.insert(phone_timeline_key(row), event_timestamp_ns)
        {
            // i128: 1700 to 2026 is past i64 nanoseconds, and a wrapped delta
            // wrote a negative gap and suppressed the long-gap flag.
            let delta_ns = i128::from(event_timestamp_ns) - i128::from(previous_timestamp_ns);
            // (Number(delta_ns) / 3.6e12).toFixed(2) -> parse back to f64
            let raw = (delta_ns as f64) / 3_600_000_000_000.0;
            let rounded = ecma_round_fixed_f64(raw, 2);
            // JS `(x || 0)` -> 0 if NaN or 0; otherwise rounded.
            if rounded == 0.0 || rounded.is_nan() {
                0.0
            } else {
                rounded
            }
        } else {
            0.0
        };
        // Most gaps round to the 0.0 the row already holds; writing that
        // back would deep-clone the shared row and invalidate its temporal
        // checkpoint part for an identical value.
        if row.data_time_gap_hours != final_v {
            *row.edit_temporal().data_time_gap_hours = final_v;
        }
    }
    rows
}

pub(crate) fn validate_remap_rules(entries: &[String]) -> BTreeMap<String, String> {
    entries
        .iter()
        .filter_map(|entry| {
            let (from, to) = entry.split_once("=>")?;
            let from = from.trim();
            let to = to.trim();
            if from.is_empty() || to.is_empty() {
                None
            } else {
                Some((from.to_string(), to.to_string()))
            }
        })
        .collect()
}

pub(crate) fn decode_source_records(csv_bytes: &[u8]) -> Vec<RawRow> {
    let mut terminated = Vec::new();
    let csv_bytes = if csv_bytes.ends_with(b"\n") {
        csv_bytes
    } else {
        terminated.reserve(csv_bytes.len() + 1);
        terminated.extend_from_slice(csv_bytes);
        terminated.push(b'\n');
        &terminated
    };
    let mut reader = CsvReader::new();
    let mut field_buf = vec![0u8; 1024];
    let mut input = csv_bytes;
    // csv-core consumes the input it wrote before reporting OutputFull, so the
    // bytes already in `field_buf` are the only copy of the front of a long
    // cell. Carry them across the resize; dropping them truncated every raw
    // value longer than the buffer to its tail.
    let mut carried: Vec<u8> = Vec::new();
    fn take_field(carried: &mut Vec<u8>, field_buf: &[u8]) -> String {
        if carried.is_empty() {
            return String::from_utf8_lossy(field_buf).into_owned();
        }
        carried.extend_from_slice(field_buf);
        let value = String::from_utf8_lossy(carried).into_owned();
        carried.clear();
        value
    }

    let mut headers = Vec::new();
    loop {
        let (result, consumed, produced) = reader.read_field(input, &mut field_buf);
        input = &input[consumed..];
        match result {
            ReadFieldResult::InputEmpty => continue,
            ReadFieldResult::OutputFull => {
                carried.extend_from_slice(&field_buf[..produced]);
                field_buf.resize(field_buf.len() * 2, 0);
            }
            ReadFieldResult::Field { record_end } => {
                headers.push(take_field(&mut carried, &field_buf[..produced]));
                if record_end {
                    break;
                }
            }
            ReadFieldResult::End => break,
        }
    }

    // Same header normalization as raw inspection: a file inspection accepts
    // must not lose a column here (a byte-order mark from an Excel re-save
    // otherwise hides the first header, `study_id` in Chronicle exports).
    let column_indices = headers
        .iter()
        .enumerate()
        .map(|(index, header)| (header.trim().trim_start_matches('\u{feff}'), index))
        .collect::<HashMap<_, _>>();
    let event = column_indices.get("event_timestamp").copied();
    let timezone = column_indices.get("timezone").copied();
    let package = column_indices.get("app_package_name").copied();
    let interaction = column_indices.get("interaction_type").copied();
    let label = column_indices.get("application_label").copied();
    let study = column_indices.get("study_id").copied();
    let participant = column_indices.get("participant_id").copied();
    let username = column_indices.get("username").copied();
    // Registered input adapters preserve original one-based source-row lineage
    // when a source interval expands into multiple canonical events.
    let literature_source_row = column_indices.get("literature_source_data_row").copied();
    // Chronicle producer identity: optional, so exports from other sources and
    // older Chronicle downloads decode as before.
    let client_event = column_indices.get("client_event_id").copied();
    let random_device = column_indices.get("random_device_id").copied();
    let uncertain = column_indices.get("uncertain_reread").copied();
    let activity_class = column_indices.get("activity_class").copied();
    let event_type = column_indices.get("event_type").copied();

    let mut row_values = vec![String::new(); headers.len()];
    let mut column_index = 0;
    let mut data_row_number = 0_u32;
    // One newline per record; pre-sizing avoids repeated reallocation of a
    // vector that reaches ~200 bytes per row on real exports.
    let estimated_rows = input.iter().filter(|&&byte| byte == b'\n').count();
    let mut raw_rows = Vec::with_capacity(estimated_rows.min(4_000_000));
    let mut strings = SharedStringPool::default();
    loop {
        let (result, consumed, produced) = reader.read_field(input, &mut field_buf);
        input = &input[consumed..];
        match result {
            ReadFieldResult::InputEmpty => continue,
            ReadFieldResult::OutputFull => {
                carried.extend_from_slice(&field_buf[..produced]);
                field_buf.resize(field_buf.len() * 2, 0);
            }
            ReadFieldResult::Field { record_end } => {
                let value = take_field(&mut carried, &field_buf[..produced]);
                if column_index < row_values.len() {
                    row_values[column_index].clear();
                    row_values[column_index].push_str(&value);
                }
                column_index += 1;
                if record_end {
                    data_row_number += 1;
                    let get = |slot: Option<usize>| -> &str {
                        slot.and_then(|index| row_values.get(index))
                            .map(String::as_str)
                            .unwrap_or("")
                    };
                    let source_data_row = get(literature_source_row)
                        .trim()
                        .parse::<u32>()
                        .ok()
                        .filter(|row| *row > 0)
                        .unwrap_or(data_row_number);
                    let client_event_id = get(client_event).trim();
                    let captured = if client_event_id.is_empty() {
                        strings.intern("")
                    } else {
                        strings.intern_owned(captured_cells(&[
                            get(event_type),
                            get(timezone),
                            get(interaction),
                            get(package),
                            get(label),
                            get(username),
                            get(activity_class),
                        ]))
                    };
                    raw_rows.push(RawRow {
                        source_data_row,
                        event_timestamp: get(event).trim().to_string(),
                        timezone: strings.intern(get(timezone).trim()),
                        app_package_name: strings.intern(get(package).trim()),
                        interaction_type: strings.intern(get(interaction).trim()),
                        application_label: strings.intern(get(label).trim()),
                        study_id: strings.intern(get(study).trim()),
                        participant_id: strings.intern(get(participant).trim()),
                        username: strings.intern(get(username).trim()),
                        client_event_id: strings.intern(client_event_id),
                        random_device_id: strings.intern(get(random_device).trim()),
                        uncertain_reread: parse_csv_boolean(get(uncertain)),
                        activity_class: strings.intern(get(activity_class).trim()),
                        captured,
                    });
                    for value in &mut row_values {
                        value.clear();
                    }
                    column_index = 0;
                }
            }
            ReadFieldResult::End => break,
        }
    }
    raw_rows
}

/// The exported cells of a captured event, length-prefixed so no cell value
/// can be mistaken for a separator: `len:cell` for each, joined by `|`.
fn captured_cells(cells: &[&str]) -> String {
    let mut out = String::with_capacity(cells.iter().map(|cell| cell.len() + 4).sum());
    for (position, cell) in cells.iter().enumerate() {
        if position > 0 {
            out.push('|');
        }
        out.push_str(&cell.len().to_string());
        out.push(':');
        out.push_str(cell);
    }
    out
}

pub(crate) fn remove_missing_timestamps(raw_rows: Vec<RawRow>) -> Vec<RawRow> {
    raw_rows
        .into_iter()
        .filter(|row| !row.event_timestamp.is_empty())
        .collect()
}

pub(crate) fn attach_device_models(raw_rows: &[RawRow]) -> BTreeMap<String, String> {
    let mut models = BTreeMap::new();
    for row in raw_rows {
        let model = models
            .entry(row.participant_id.to_string())
            .or_insert_with(|| "Android".to_owned());
        if model != "Amazon Fire"
            && AMAZON_APPS
                .iter()
                .any(|package| row.app_package_name.contains(package))
        {
            *model = "Amazon Fire".to_owned();
        }
    }
    models
}

pub(crate) fn bind_processing_timestamp(value: &str) -> String {
    value.to_string()
}

/// The one device each (study, participant) has in the input, for those with
/// exactly one: a row of theirs stored without a device (before the server
/// recorded devices) belongs to that phone's timeline. A participant with two
/// or more devices has no entry; their device-less rows stay apart.
pub(crate) fn sole_devices(raw_rows: &[RawRow]) -> AHashMap<(&str, &str), &SharedString> {
    let mut devices = AHashMap::<(&str, &str), Option<&SharedString>>::new();
    for raw in raw_rows.iter().filter(|raw| !raw.random_device_id.is_empty()) {
        devices
            .entry((raw.study_id.as_str(), raw.participant_id.as_str()))
            .and_modify(|sole| {
                if sole.is_some_and(|device| *device != raw.random_device_id) {
                    *sole = None;
                }
            })
            .or_insert(Some(&raw.random_device_id));
    }
    devices
        .into_iter()
        .filter_map(|(key, sole)| Some((key, sole?)))
        .collect()
}

/// Rows without a device whose participant has several devices in the study:
/// they cannot be put on one phone's timeline and form their own.
pub(crate) fn count_device_less_rows_apart(rows: &[Row]) -> u32 {
    let with_device: AHashSet<(&str, &str)> = rows
        .iter()
        .filter(|row| !row.random_device_id.is_empty())
        .map(|row| (row.study_id.as_str(), row.participant_id.as_str()))
        .collect();
    rows.iter()
        .filter(|row| {
            row.timeline_device_id.is_empty()
                && with_device.contains(&(row.study_id.as_str(), row.participant_id.as_str()))
        })
        .count() as u32
}

pub(crate) fn canonicalize_source_rows(
    raw_rows: &[RawRow],
    fallback_timezone: &str,
    interaction_remap: &BTreeMap<String, String>,
    possible_device_models: &BTreeMap<String, String>,
) -> Result<Vec<Row>, String> {
    let fallback: Tz = fallback_timezone
        .parse()
        .map_err(|error| format!("tz {fallback_timezone}: {error}"))?;
    let mut strings = SharedStringPool::default();
    let empty_usage_flags = strings.intern("[]");
    let mut date_memo = LocalDateMemo::default();
    let sole_devices = sole_devices(raw_rows);
    raw_rows
        .iter()
        .enumerate()
        .map(|(index, raw)| {
            let possible_device_model = strings.intern(
                possible_device_models
                    .get(raw.participant_id.as_str())
                    .map(String::as_str)
                    .unwrap_or("Android"),
            );
            // PHI safety: raw cell values must never enter error strings
            // surfaced to the UI/console — report the row position instead.
            let event_timestamp_ns = parse_chronicle_timestamp_ns(&raw.event_timestamp)
                .ok_or_else(|| {
                    format!(
                        "Invalid event_timestamp at data row {}",
                        raw.source_data_row
                    )
                })?;
            // Blank and literal "None" timezone cells are both documented
            // missing-timezone shapes; keep this in lockstep with
            // discover_timezones_v2_native and inspect_raw_file_v1.
            let timezone = if raw.timezone.is_empty() || raw.timezone == "None" {
                "UTC"
            } else {
                raw.timezone.as_str()
            };
            let interaction_type = match interaction_remap.get(raw.interaction_type.as_str()) {
                Some(mapped) => mapped.as_str(),
                None => normalize_interaction_type_local(&raw.interaction_type),
            };
            let mut row = Row::new(RowData {
                source_data_rows: SourceDataRows::single(raw.source_data_row),
                lineage_searches: empty_lineage_searches(),
                study_id: strings.intern(&raw.study_id),
                participant_id: strings.intern(&raw.participant_id),
                random_device_id: strings.intern(&raw.random_device_id),
                timeline_device_id: if raw.random_device_id.is_empty() {
                    sole_devices
                        .get(&(raw.study_id.as_str(), raw.participant_id.as_str()))
                        .map(|device| strings.intern(device.as_str()))
                        .unwrap_or_default()
                } else {
                    strings.intern(&raw.random_device_id)
                },
                possible_device_model: possible_device_model.clone(),
                username: if let Some(canonical) =
                    attribution::canonical_answer_spelling(&raw.username)
                {
                    strings.intern(canonical)
                } else if raw.username.contains("Target child") {
                    strings.intern_owned(raw.username.replace("Target child", "Target Child"))
                } else {
                    strings.intern(&raw.username)
                },
                application_label: strings.intern(&raw.application_label),
                interaction_type: strings.intern(interaction_type),
                app_package_name: strings.intern(&raw.app_package_name),
                event_timestamp_ns,
                timezone: strings.intern(timezone),
                data_time_gap_hours: 0.0,
                date: SharedString::default(),
                day: 0,
                weekday_mf: 0,
                weekday_mth: 0,
                weekday_su_th: 0,
                hour: 0,
                quarter: 0,
                // Written field by field so this constructor still names every
                // carried field; an all-empty value allocates no box.
                episode_timing: EpisodeTiming::from(RowEpisodeTiming {
                    start_timestamp_ns: None,
                    stop_timestamp_ns: None,
                    duration_seconds: None,
                    duration_minutes: None,
                    raw_episode_start_timestamp_ns: None,
                    raw_episode_stop_timestamp_ns: None,
                    raw_episode_duration_ns: None,
                    minimum_duration_qualified: None,
                    minimum_duration_aggregate_eligible: true,
                    minimum_duration_blank_applied: false,
                    concurrent_subinterval_floor_blank_applied: false,
                    minimum_duration_drop_pending: false,
                    maximum_duration_qualified: None,
                    maximum_duration_aggregate_eligible: true,
                    maximum_duration_drop_pending: false,
                    maximum_duration_trimmed_ns: None,
                    effective_endpoint_reason: None,
                    screen_usage_last_activity_timestamp_ns: None,
                    screen_usage_tail_gap_seconds: None,
                }),
                micro_use_classification: None,
                screen_usage_end_reason: None,
                app_usage_end_reason: None,
                screen_interval_id: None,
                schoedel_completion: None,
                usage_session_id: None,
                screen_usage_end_reason_confidence: None,
                screen_usage_stop_event_type: None,
                screen_usage_foreground_app_package: None,
                screen_usage_app_observed: None,
                screen_usage_session_classification: None,
                screen_usage_apps_forcing_screen_open_label: None,
                screen_usage_lock_screen_only: None,
                any_app_usage_flags: empty_usage_flags.clone(),
                valid_app_new_engage_30s: 0,
                valid_app_new_engage_custom: 0,
                valid_app_switched_app: 0,
                valid_app_usage_time_gap_hours: 0.0,
                any_app_new_engage_30s: 0,
                any_app_new_engage_custom: 0,
                any_app_switched_app: 0,
                any_app_usage_time_gap_hours: 0.0,
                genre_id_scraped: None,
                broad_app_category: None,
                codebook_fields: empty_codebook_fields(),
                codebook_genre_fields_cleared: None,
                index,
                usage_layer: None,
            });
            let row_timezone = row.timezone.parse().unwrap_or(fallback);
            populate_time_columns(&mut row, row_timezone, &mut date_memo);
            row.date = strings.intern(row.date.as_str());
            Ok(row)
        })
        .collect()
}

/// Where a row sorts among rows sharing its instant. A handover — one app
/// pausing as the next resumes — is stamped at a single instant often enough
/// that the upstream processor rounds to 10 ms to MAKE the tie, then sorts
/// foreground before background so the arriving app is always seen first
/// (`preprocessing.py:28`/`:53` and `utils.get_action` in
/// methodic-labs/chronicle-processing). Without that, the order two rows
/// happen to occupy in the export decides how the episode reads.
pub(crate) fn handover_rank(row: &Row) -> u8 {
    match row.interaction_type.as_str() {
        ACTIVITY_RESUMED => 0,
        ACTIVITY_PAUSED => 1,
        // The upstream's `get_action` returns no rank for every other type, and
        // pandas sorts those last.
        _ => 2,
    }
}

pub(crate) fn order_source_records(mut rows: Vec<Row>) -> Vec<Row> {
    rows.sort_by(|left, right| {
        left.event_timestamp_ns
            .cmp(&right.event_timestamp_ns)
            .then(handover_rank(left).cmp(&handover_rank(right)))
            .then(left.index.cmp(&right.index))
    });
    rows
}

/// Drop backward source timestamps within each participant before the normal sort.
pub(crate) fn order_source_records_with_policy(
    rows: Vec<Row>,
    drop_out_of_source_order_events: bool,
) -> Vec<Row> {
    if !drop_out_of_source_order_events {
        return order_source_records(rows);
    }
    // Source order is one phone's upload order: an event of another phone,
    // or of the same participant in another study, is never "backwards"
    // against this phone's latest event.
    let mut latest_by_timeline = AHashMap::<TimelineKey, i64>::new();
    order_source_records(
        rows.into_iter()
            .filter(|row| match latest_by_timeline.get_mut(&phone_timeline_key(row)) {
                Some(latest) if row.event_timestamp_ns < *latest => false,
                Some(latest) => {
                    *latest = row.event_timestamp_ns;
                    true
                }
                None => {
                    latest_by_timeline.insert(phone_timeline_key(row), row.event_timestamp_ns);
                    true
                }
            })
            .collect(),
    )
}

pub(crate) fn rows_are_event_ordered(rows: &[Row]) -> bool {
    rows.windows(2).all(|pair| {
        pair[0]
            .event_timestamp_ns
            .cmp(&pair[1].event_timestamp_ns)
            .then(pair[0].index.cmp(&pair[1].index))
            .is_le()
    })
}

pub(crate) fn rows_have_strictly_increasing_timestamps(rows: &[Row]) -> bool {
    rows.windows(2)
        .all(|pair| pair[0].event_timestamp_ns < pair[1].event_timestamp_ns)
}

pub(crate) fn collect_timezone_observations(rows: &[Row]) -> BTreeSet<String> {
    // Row timezones repeat heavily; dedupe on the shared &str before
    // allocating one String per unique zone.
    let mut unique = AHashSet::<&str>::new();
    rows.iter()
        .filter(|row| unique.insert(row.timezone.as_str()))
        .map(|row| row.timezone.to_string())
        .collect()
}

pub(crate) fn estimate_dominant_timezone(rows: &[Row]) -> String {
    let mut counts = AHashMap::<&str, usize>::new();
    let mut primary = "UTC";
    let mut primary_count = 0;
    for row in rows {
        if row.timezone.is_empty() {
            continue;
        }
        let count = counts.entry(row.timezone.as_str()).or_default();
        *count += 1;
        if *count > primary_count {
            primary = row.timezone.as_str();
            primary_count = *count;
        }
    }
    primary.to_string()
}

pub(crate) fn resolve_timezone_strategy(
    mut rows: Arc<Vec<Row>>,
    selected_timezone: &str,
    handling: &str,
    primary_timezone: &str,
) -> Result<TimezoneSelection, String> {
    let (target_timezone, action) = match handling {
        "selected-filter" => {
            if selected_timezone.trim().is_empty() {
                return Err("selected timezone is required for selected-filter".into());
            }
            if rows.iter().any(|row| row.timezone != selected_timezone) {
                let mut filtered = (*rows).clone();
                filtered.retain(|row| row.timezone == selected_timezone);
                rows = Arc::new(filtered);
            }
            if rows.is_empty() {
                return Err(format!(
                    "selected timezone {selected_timezone} is not present in the input; filtering would remove all rows"
                ));
            }
            (selected_timezone.to_string(), "filtered_to_selected")
        }
        "selected-convert" => {
            if selected_timezone.trim().is_empty() {
                return Err("selected timezone is required for selected-convert".into());
            }
            (selected_timezone.to_string(), "converted_to_selected")
        }
        "primary-filter" => {
            if rows.iter().any(|row| row.timezone != primary_timezone) {
                let mut filtered = (*rows).clone();
                filtered.retain(|row| row.timezone == primary_timezone);
                rows = Arc::new(filtered);
            }
            (primary_timezone.to_string(), "filtered_to_primary")
        }
        "primary-convert" => (primary_timezone.to_string(), "converted_to_primary"),
        other => return Err(format!("unsupported timezone handling: {other}")),
    };
    Ok(TimezoneSelection {
        rows,
        target_timezone,
        action,
    })
}

pub(crate) fn standardize_event_clock(
    mut rows: Vec<Row>,
    target_timezone: &str,
) -> Result<Vec<Row>, String> {
    let timezone: Tz = target_timezone
        .parse()
        .map_err(|error| format!("tz: {error}"))?;
    let mut strings = SharedStringPool::default();
    let target_timezone = strings.intern(target_timezone);
    let mut date_memo = LocalDateMemo::default();
    for row in &mut rows {
        if row.timezone == target_timezone {
            continue;
        }
        *row.edit_temporal().timezone = target_timezone.clone();
        populate_time_columns(row, timezone, &mut date_memo);
        let date = strings.intern(row.date.as_str());
        *row.edit_temporal().date = date;
    }
    Ok(rows)
}

pub(crate) fn summarize_row_selection(before: u32, after: u32) -> RowCountReport {
    RowCountReport {
        before,
        after,
        removed: before.saturating_sub(after),
    }
}

pub(crate) fn coalesce_duplicate_event_keys(
    rows: Vec<Row>,
    enabled: bool,
    identities: &ProducerIdentities,
) -> Vec<Row> {
    coalesce_duplicate_event_keys_with_report(rows, enabled, identities).rows
}

pub(crate) fn coalesce_duplicate_event_keys_with_report(
    rows: Vec<Row>,
    enabled: bool,
    identities: &ProducerIdentities,
) -> ExactRowDeduplication {
    if enabled {
        deduplicate_exact_rows_with_report(rows, identities)
    } else {
        ExactRowDeduplication {
            rows,
            report: ProducerIdentityReport::default(),
        }
    }
}

pub(crate) fn disambiguate_duplicate_timestamps(
    rows: Vec<Row>,
    enabled: bool,
    same_app_stop_types: &[String],
    other_stop_types: &[String],
    identities: &ProducerIdentities,
) -> Vec<Row> {
    if !enabled {
        return rows;
    }
    order_duplicate_timestamps(rows, same_app_stop_types, other_stop_types, identities)
}

pub(crate) fn mark_gaps(rows: Vec<Row>) -> Vec<Row> {
    derive_time_gap_evidence(rows)
}

pub(crate) struct TimezoneMetadata<'a> {
    pub(crate) action: &'a str,
    pub(crate) target_timezone: &'a str,
}

pub(crate) fn timezone_metadata<'a>(
    target_timezone: &'a str,
    action: &'a str,
) -> TimezoneMetadata<'a> {
    TimezoneMetadata {
        action,
        target_timezone,
    }
}

impl TimezoneMetadata<'_> {
    pub(crate) fn checkpoint_payload(&self) -> serde_json::Value {
        // Fingerprints distinguish maps from structs, even with identical JSON.
        serde_json::json!({"targetTimezone": self.target_timezone, "action": self.action})
    }
}
