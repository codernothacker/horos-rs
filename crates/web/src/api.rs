//! For our own pages. The browser gets numbers of the library, which say nothing by
//! themselves, and each is checked against what the account may see.

use std::io::{self, Read, Write};

use hyper::Response;
use hyper::header::{self, HeaderValue};
use serde::Serialize;
use viewer_library::{
    DateRange, SeriesRow, StoredFile, StudyFilter, StudyId, StudyRow, display_name,
};
use viewer_net::uid;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::body::{Answer, answer as answer_with, json, pieces, whole};
use crate::model::{Account, Action};
use crate::parse::{Outcome, Refusal, dates, number, query};
use crate::picture::{Rgb, load, values};
use crate::route::Asked;
use crate::site::{FAILED, NOT_THERE, PAGE};

#[derive(Serialize)]
struct Study {
    id: i64,
    patient: String,
    patient_id: String,
    birth_date: String,
    sex: String,
    date: String,
    time: String,
    description: String,
    accession: String,
    modalities: Vec<String>,
    series: u32,
    images: u32,
}

impl From<StudyRow> for Study {
    fn from(r: StudyRow) -> Self {
        Self {
            id: r.id.0,
            patient: display_name(&r.patient_name),
            patient_id: r.patient_id,
            birth_date: r.patient_birth_date,
            sex: r.patient_sex,
            date: r.study_date,
            time: r.study_time,
            description: r.description,
            accession: r.accession_number,
            modalities: r.modalities,
            series: r.series_count,
            images: r.image_count,
        }
    }
}

#[derive(Serialize)]
struct Series {
    id: i64,
    number: Option<i32>,
    modality: String,
    description: String,
    images: u32,
    /// 0 for reports and the like, which are not shown in the browser.
    frames: u32,
}

impl From<SeriesRow> for Series {
    fn from(r: SeriesRow) -> Self {
        let mut description = r.description;
        if !r.split_label.is_empty() {
            description = format!("{description} ({})", r.split_label);
        }
        Self {
            id: r.id.0,
            number: r.series_number,
            modality: r.modality,
            description,
            images: r.image_count,
            frames: r.frame_count,
        }
    }
}

pub(crate) async fn answer(
    asked: &Asked,
    account: Account,
    path: &[&str],
) -> Outcome<Response<Answer>> {
    let site = &asked.site;
    match path {
        ["session"] => Ok(json(&serde_json::json!({
            "name": account.name,
            "files": account.files,
            "upload": account.upload,
            "all": account.albums.is_none(),
            "ends": asked.ends(&asked.cookie().unwrap_or_default()),
        }))),
        ["studies"] => {
            let (filter, offset) = filter(asked)?;
            let own = account.clone();
            let rows = site.on_thread(move |s| s.studies(&own, &filter, offset, PAGE, None));
            let (rows, more) = rows.await?;
            asked.log(&account, Action::Search, None).await;
            let rows: Vec<Study> = rows.into_iter().map(Study::from).collect();
            Ok(json(&serde_json::json!({ "studies": rows, "more": more })))
        }
        ["studies", study] => {
            let (study, own) = (number::<i64>(study)?, account.clone());
            let found = site.on_thread(move |s| {
                let row = s.study(&own, study)?;
                let series = s.series(&row)?;
                Ok((row.row, series))
            });
            let (row, series) = found.await?;
            asked.log(&account, Action::Open, Some(row.id)).await;
            let series: Vec<Series> = series.into_iter().map(Series::from).collect();
            Ok(json(&serde_json::json!({
                "study": Study::from(row),
                "series": series,
            })))
        }
        ["studies", study, "series", series, "picture"] => {
            let (study, series): (i64, i64) = (number(study)?, number(series)?);
            let own = account.clone();
            let png = site.on_thread(move |s| {
                let row = s.study(&own, study)?;
                let mut rows = s.series(&row)?.into_iter();
                let one = rows.find(|r| r.id.0 == series).ok_or(NOT_THERE)?;
                let made = s.picture(&row, one.id)?;
                let rgb = Rgb::of_rgba([made.width, made.height], &made.rgba);
                rgb.png().ok_or(FAILED)
            });
            let png = png.await?;
            asked
                .log(&account, Action::View, Some(StudyId(study)))
                .await;
            Ok(whole("image/png", png))
        }
        ["studies", study, "series", series, "frames", frame] => {
            let (study, series): (i64, i64) = (number(study)?, number(series)?);
            let frame: usize = number(frame)?;
            let own = account.clone();
            let bytes = site.on_thread(move |s| {
                let mut frames = s.frames(&own, study, series)?;
                if frames.get(frame).is_some_and(|f| !f.source.path.exists()) {
                    s.forget_frames(series);
                    frames = s.frames(&own, study, series)?;
                }
                let frame = frames.get(frame).ok_or(NOT_THERE)?;
                let loaded = load(&s.source, &frame.source);
                let loaded =
                    loaded.ok_or(Refusal(422, "this image cannot be shown in a browser"))?;
                s.keep(own.id, values(&loaded))
            });
            let bytes = bytes.await?;
            asked
                .log(&account, Action::View, Some(StudyId(study)))
                .await;
            Ok(whole("application/octet-stream", bytes))
        }
        _ => Err(NOT_THERE),
    }
}

fn filter(asked: &Asked) -> Outcome<(StudyFilter, usize)> {
    let (mut filter, mut offset) = (StudyFilter::default(), 0);
    let (mut from, mut to) = (None, None);
    for (name, value) in query(&asked.parts.uri)? {
        if value.is_empty() {
            continue;
        }
        match name.as_str() {
            "text" => filter.text = value,
            "modality" => filter.modalities = vec![value],
            "from" => from = dates(&value)?.0,
            "to" => to = dates(&value)?.0,
            "offset" => offset = number(&value)?,
            _ => return Err(Refusal(400, "this condition is not known")),
        }
    }
    if from.is_some() || to.is_some() {
        filter.study_date = Some(DateRange::Between { from, to });
    }
    Ok((filter, offset))
}

/// All files of a study as they are, in a zip file that is made while it is sent.
pub(crate) async fn download(
    asked: &Asked,
    account: Account,
    study: i64,
) -> Outcome<Response<Answer>> {
    if !account.files {
        return Err(Refusal(403, "this account cannot take files"));
    }
    let own = account.clone();
    let files = asked.site.on_thread(move |s| {
        let study = s.study(&own, study)?;
        s.files(&study)
    });
    let files = files.await?;
    let permit = asked.site.long(account.id).await?;
    asked
        .log(&account, Action::Download, Some(StudyId(study)))
        .await;
    let (site, id) = (asked.site.clone(), account.id);
    let body = pieces(
        move |out| {
            let mut out = site.watched(id, StudyId(study), true, out);
            zip(&files, &mut out)
        },
        permit,
    );
    let mut out = answer_with("application/zip", body);
    // Without the name of the patient.
    let name = HeaderValue::from_static("attachment; filename=\"study.zip\"");
    out.headers_mut().insert(header::CONTENT_DISPOSITION, name);
    Ok(out)
}

fn zip(files: &[StoredFile], out: &mut impl Write) -> io::Result<()> {
    let mut zip = ZipWriter::new_stream(out);
    let mut series = Vec::new();
    for (i, file) in files.iter().enumerate() {
        let place = series.iter().position(|s| *s == file.series);
        let place = place.unwrap_or_else(|| {
            series.push(file.series);
            series.len() - 1
        });
        let mut from = std::fs::File::open(&file.path)?;
        let plain = [uid::EXPLICIT_VR_LE, uid::IMPLICIT_VR_LE];
        let packed = !plain.contains(&file.transfer_syntax_uid.as_str());
        let options = SimpleFileOptions::default()
            .compression_method(match packed {
                true => CompressionMethod::Stored,
                false => CompressionMethod::Deflated,
            })
            .compression_level((!packed).then_some(1))
            .large_file(from.metadata()?.len() >= u64::from(u32::MAX));
        let name = format!("SERIES{:03}/IMAGE{:05}.dcm", place + 1, i + 1);
        zip.start_file(name, options)?;
        copy(&mut from, &mut zip)?;
    }
    zip.finish()?.into_inner().flush()
}

pub(crate) fn copy(from: &mut impl Read, to: &mut impl Write) -> io::Result<()> {
    let mut buffer = vec![0; 64 * 1024];
    loop {
        match from.read(&mut buffer)? {
            0 => return Ok(()),
            n => to.write_all(&buffer[..n])?,
        }
    }
}
