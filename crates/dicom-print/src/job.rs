//! A film session: one film after the other, on one association.

use crate::printer::{About, Color, Printer};
use crate::status::{Error, Failed, Note, Step, term};
use dicom_core::value::{DataSetSequence, PrimitiveValue};
use dicom_core::{DataElement, Tag, VR};
use dicom_dictionary_std::{tags, uids};
use dicom_object::InMemDicomObject;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::runtime::{Builder, Runtime};
use viewer_net::{
    Answer, Call, CancellationToken, DicomClient, Event, Service, Session, Status, StatusClass,
};

const GREY: &str = uids::BASIC_GRAYSCALE_PRINT_MANAGEMENT_META;
const COLOR: &str = uids::BASIC_COLOR_PRINT_MANAGEMENT_META;
const LUT: &str = uids::PRESENTATION_LUT;
const JOB: &str = uids::PRINT_JOB;
const SESSION: &str = uids::BASIC_FILM_SESSION;
const FILM: &str = uids::BASIC_FILM_BOX;

/// Referenced Print Job Sequence. The dictionary has another one with this name.
const PRINT_JOB_SEQUENCE: Tag = Tag(0x2100, 0x0500);
/// That one. Some answer with it, though the standard does not want it there.
const OTHER_PRINT_JOB_SEQUENCE: Tag = Tag(0x2120, 0x0070);

/// How often somebody who wants to stop is heard, and how often a job is asked how it is.
const LOOK: Duration = Duration::from_millis(50);
const PAUSE: Duration = Duration::from_millis(500);

/// Asked again and again, also while the printer does not answer.
pub type Stop = Arc<dyn Fn() -> bool + Send + Sync>;

/// One film.
#[derive(Clone)]
pub struct Page {
    /// Columns and rows.
    pub size: [u32; 2],
    /// From the top left, without gaps: a byte for a dot, or red, green and blue of it.
    pub dots: Vec<u8>,
    /// Width on the film in mm, when it has to be just that.
    pub width: Option<f64>,
    pub landscape: bool,
}

/// What has become of pages that were accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Printed {
    /// The printer said that all are done.
    Done,
    /// It is still at work.
    Working,
    /// It does not tell.
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Done {
    pub pages: usize,
    pub printed: Printed,
    pub notes: Vec<Note>,
}

/// Runs what is asynchronous on the thread of the caller.
struct Worker {
    /// None only while it is dropped.
    runtime: Option<Runtime>,
    stop: Stop,
}

impl Worker {
    fn new(stop: Stop) -> Result<Self, Error> {
        let runtime = Builder::new_current_thread().enable_all().build();
        Ok(Self {
            runtime: Some(runtime.map_err(Error::System)?),
            stop,
        })
    }

    /// `work` gets a token that is cancelled when somebody wants to stop, and has to end then.
    fn run<T>(
        &self,
        work: impl AsyncFnOnce(&CancellationToken) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let Some(runtime) = &self.runtime else {
            return Err(Error::Cancelled);
        };
        runtime.block_on(async {
            let token = CancellationToken::new();
            let watch = async {
                while !(self.stop)() {
                    tokio::time::sleep(LOOK).await;
                }
                token.cancel();
                // The work ends by itself.
                std::future::pending::<()>().await;
            };
            tokio::select! {
                biased;
                done = work(&token) => done,
                () = watch => Err(Error::Cancelled),
            }
        })
    }
}

impl Drop for Worker {
    /// A name that is still being looked up is not waited for.
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

/// A print job that the printer has made of a film.
struct Queued {
    uid: String,
    /// None when it does not tell, or no more.
    state: Option<Printed>,
}

/// The conversation about a job.
struct Talk {
    session: Session,
    /// The meta class: grey or colour.
    context: &'static str,
    image_box: &'static str,
    printer: Printer,
    lut: Option<String>,
    film_session: String,
    jobs: Vec<Queued>,
    /// The printer still has it in its memory.
    last_film: Option<String>,
    notes: BTreeSet<Note>,
    /// Of the last request to print, no answer has come yet.
    asked: bool,
}

pub struct Job {
    worker: Worker,
    talk: Option<Talk>,
    accepted: usize,
}

fn text(tag: Tag, vr: VR, value: &str) -> DataElement<InMemDicomObject> {
    DataElement::new(tag, vr, PrimitiveValue::from(value))
}

fn number(tag: Tag, value: u16) -> DataElement<InMemDicomObject> {
    DataElement::new(tag, VR::US, PrimitiveValue::from(value))
}

fn item(tag: Tag, item: InMemDicomObject) -> DataElement<InMemDicomObject> {
    DataElement::new(tag, VR::SQ, DataSetSequence::from(vec![item]))
}

/// A reference to an instance.
fn reference(tag: Tag, class: &str, instance: &str) -> DataElement<InMemDicomObject> {
    let of = [
        text(tags::REFERENCED_SOP_CLASS_UID, VR::UI, class),
        text(tags::REFERENCED_SOP_INSTANCE_UID, VR::UI, instance),
    ];
    item(tag, InMemDicomObject::from_element_iter(of))
}

fn value(data: Option<&InMemDicomObject>, tag: Tag) -> Option<String> {
    let text = data?.get(tag)?.to_str().ok()?;
    let text = text.trim_matches(['\0', ' ']);
    (!text.is_empty()).then(|| text.to_owned())
}

/// The first instance in a sequence of references.
fn referenced(data: Option<&InMemDicomObject>, tag: Tag) -> Option<String> {
    let items = data?.get(tag)?.items()?;
    value(items.first(), tags::REFERENCED_SOP_INSTANCE_UID)
}

async fn connect(client: &DicomClient, token: &CancellationToken) -> Result<Session, Error> {
    Ok(client.open(&[GREY, COLOR, LUT, JOB], token).await?)
}

async fn look_at(
    session: &mut Session,
    context: &str,
    token: &CancellationToken,
) -> Result<About, Error> {
    let call = Call {
        service: Service::Get,
        context,
        sop_class: uids::PRINTER,
        sop_instance: Some(uids::PRINTER_INSTANCE),
        attributes: &[
            tags::MANUFACTURER_MODEL_NAME,
            tags::PRINTER_STATUS,
            tags::PRINTER_STATUS_INFO,
        ],
        data: None,
    };
    let answer = session.call(&call, token).await?;
    let about = |tag| value(answer.data.as_ref(), tag).unwrap_or_default();
    let status = about(tags::PRINTER_STATUS).to_ascii_uppercase();
    let model = about(tags::MANUFACTURER_MODEL_NAME);
    Ok(About {
        status: match status.as_str() {
            "NORMAL" | "WARNING" | "FAILURE" => status,
            _ => String::new(),
        },
        info: term(&about(tags::PRINTER_STATUS_INFO)),
        model: model.chars().filter(|c| !c.is_control()).take(64).collect(),
        grey: session.accepts(GREY),
        color: session.accepts(COLOR),
        lut: session.accepts(LUT),
    })
}

/// Asks a printer how it is and what it can do. Nothing is printed.
pub fn about(printer: &Printer, stop: Stop) -> Result<About, Error> {
    let client = printer.client()?;
    Worker::new(stop)?.run(async |token| {
        let mut session = connect(&client, token).await?;
        let context = if session.accepts(GREY) { GREY } else { COLOR };
        let about = look_at(&mut session, context, token).await;
        match &about {
            Ok(_) => session.release().await,
            Err(_) => session.abort().await,
        }
        about
    })
}

impl Talk {
    /// Everything up to the first film.
    async fn begin(
        printer: &Printer,
        client: &DicomClient,
        token: &CancellationToken,
    ) -> Result<Self, Error> {
        let session = connect(client, token).await?;
        let (context, image_box, missing) = match printer.color {
            Color::Grey => (GREY, uids::BASIC_GRAYSCALE_IMAGE_BOX, Error::NoGrey),
            Color::Rgb => (COLOR, uids::BASIC_COLOR_IMAGE_BOX, Error::NoColor),
        };
        let mut talk = Self {
            context,
            image_box,
            printer: printer.clone(),
            lut: None,
            film_session: String::new(),
            jobs: Vec::new(),
            last_film: None,
            notes: BTreeSet::new(),
            asked: false,
            session,
        };
        if !talk.session.accepts(context) {
            let other = [GREY, COLOR].iter().any(|c| talk.session.accepts(c));
            talk.session.release().await;
            return Err(match other {
                true => missing,
                false => viewer_net::Error::NoAcceptedContext.into(),
            });
        }
        match talk.prepare(token).await {
            Ok(()) => Ok(talk),
            Err(e) => {
                talk.session.abort().await;
                Err(e)
            }
        }
    }

    async fn prepare(&mut self, token: &CancellationToken) -> Result<(), Error> {
        let about = look_at(&mut self.session, self.context, token).await?;
        match about.status.as_str() {
            "FAILURE" => return Err(Error::PrinterFailed(about.info)),
            "WARNING" => drop(self.notes.insert(Note::Warning(about.info))),
            _ => {}
        }
        let grey = self.printer.color == Color::Grey;
        if grey && self.session.accepts(LUT) {
            let shape = [text(tags::PRESENTATION_LUT_SHAPE, VR::CS, "IDENTITY")];
            let answer = self.create(LUT, LUT, shape, token).await?;
            if answer.status.is_accepted() {
                self.lut = answer.sop_instance;
            }
        }
        if grey && self.lut.is_none() {
            self.notes.insert(Note::OwnGreys);
        }
        let p = &self.printer;
        let copies = p.copies.to_string();
        let wanted = [
            text(tags::NUMBER_OF_COPIES, VR::IS, &copies),
            text(tags::PRINT_PRIORITY, VR::CS, p.priority.term()),
            text(tags::MEDIUM_TYPE, VR::CS, p.medium.term()),
            text(tags::FILM_DESTINATION, VR::CS, p.destination.term()),
        ];
        let answer = self.create(self.context, SESSION, wanted, token).await?;
        self.heed(Step::Session, answer.status)?;
        let given = value(answer.data.as_ref(), tags::NUMBER_OF_COPIES);
        if given.is_some_and(|n| n != copies) {
            self.notes.insert(Note::Copies);
        }
        self.film_session = answer.sop_instance.ok_or(Error::Answer)?;
        Ok(())
    }

    async fn create(
        &mut self,
        context: &str,
        class: &str,
        elements: impl IntoIterator<Item = DataElement<InMemDicomObject>>,
        token: &CancellationToken,
    ) -> Result<Answer, Error> {
        let data = InMemDicomObject::from_element_iter(elements);
        let call = Call {
            service: Service::Create,
            context,
            sop_class: class,
            sop_instance: None,
            attributes: &[],
            data: Some(&data),
        };
        Ok(self.session.call(&call, token).await?)
    }

    /// Fails, or remembers a warning.
    fn heed(&mut self, step: Step, status: Status) -> Result<(), Error> {
        match (status.class(), status.code()) {
            (StatusClass::Success, _) => {}
            (StatusClass::Warning, 0xB604 | 0xB60A) => drop(self.notes.insert(Note::Resized)),
            (StatusClass::Warning, 0xB609) => drop(self.notes.insert(Note::Cropped)),
            // The film has no image: that was not what was asked for.
            (StatusClass::Warning, 0xB603) => return Err(Error::Refused(step, status)),
            // It keeps no session in memory, which nobody needs here.
            (StatusClass::Warning, 0xB600) => {}
            (StatusClass::Warning, _) => drop(self.notes.insert(Note::Settings)),
            _ => return Err(Error::Refused(step, status)),
        }
        Ok(())
    }

    async fn page(&mut self, page: Page, token: &CancellationToken) -> Result<(), Error> {
        // What was accepted before may have failed by now.
        self.look_after_jobs(token).await?;
        self.forget_film(token).await?;
        let (film, image) = self.film(&page, token).await?;
        let exact = page.width.is_some();
        let data = image_box(page, self.printer.color)?;
        let set = Call {
            service: Service::Set,
            context: self.context,
            sop_class: self.image_box,
            sop_instance: Some(&image),
            attributes: &[],
            data: Some(&data),
        };
        let status = self.session.call(&set, token).await?.status;
        drop(data);
        // Nothing is on a film yet, so it is not too late.
        match status.code() {
            0xB609 => return Err(Error::Cropped),
            0xB604 | 0xB60A if exact => return Err(Error::Resized),
            _ => self.heed(Step::Image, status)?,
        }
        self.asked = true;
        let print = Call {
            service: Service::Action(1),
            context: self.context,
            sop_class: FILM,
            sop_instance: Some(&film),
            attributes: &[],
            data: None,
        };
        let answer = self.session.call(&print, token).await?;
        self.asked = false;
        self.heed(Step::Print, answer.status)?;
        let data = answer.data.as_ref();
        let job = referenced(data, PRINT_JOB_SEQUENCE)
            .or_else(|| referenced(data, OTHER_PRINT_JOB_SEQUENCE));
        let known = job.is_some();
        self.jobs.push(Queued {
            uid: job.unwrap_or_default(),
            state: known.then_some(Printed::Working),
        });
        self.last_film = Some(film);
        Ok(())
    }

    /// Frees the memory of the printer. That it cannot do so harms nobody.
    async fn forget_film(&mut self, token: &CancellationToken) -> Result<(), Error> {
        let Some(film) = self.last_film.take() else {
            return Ok(());
        };
        let delete = Call {
            service: Service::Delete,
            context: self.context,
            sop_class: FILM,
            sop_instance: Some(&film),
            attributes: &[],
            data: None,
        };
        self.session.call(&delete, token).await?;
        Ok(())
    }

    /// Makes an empty film. Gives its instance and that of its image box.
    async fn film(
        &mut self,
        page: &Page,
        token: &CancellationToken,
    ) -> Result<(String, String), Error> {
        let p = &self.printer;
        let orientation = if page.landscape {
            "LANDSCAPE"
        } else {
            "PORTRAIT"
        };
        // The colour of the page goes on behind its edges.
        let (around, light, room) = match p.medium.is_paper() {
            true => ("WHITE", 150, 0),
            false => ("BLACK", 2000, 10),
        };
        let size = p.film.term();
        let mut wanted = vec![
            text(tags::IMAGE_DISPLAY_FORMAT, VR::ST, "STANDARD\\1,1"),
            reference(
                tags::REFERENCED_FILM_SESSION_SEQUENCE,
                SESSION,
                &self.film_session,
            ),
            text(tags::FILM_ORIENTATION, VR::CS, orientation),
            text(tags::FILM_SIZE_ID, VR::CS, size),
            text(tags::MAGNIFICATION_TYPE, VR::CS, p.magnification.term()),
            text(tags::BORDER_DENSITY, VR::CS, around),
            text(tags::EMPTY_IMAGE_DENSITY, VR::CS, around),
            text(tags::TRIM, VR::CS, "NO"),
        ];
        if let Some(density) = p.max_density {
            wanted.push(number(tags::MAX_DENSITY, density));
        }
        if !p.configuration.trim().is_empty() {
            let text = text(
                tags::CONFIGURATION_INFORMATION,
                VR::ST,
                p.configuration.trim(),
            );
            wanted.push(text);
        }
        if let Some(lut) = &self.lut {
            wanted.push(reference(
                tags::REFERENCED_PRESENTATION_LUT_SEQUENCE,
                LUT,
                lut,
            ));
            // The curve of the standard display depends on them.
            wanted.push(number(tags::ILLUMINATION, light));
            wanted.push(number(tags::REFLECTED_AMBIENT_LIGHT, room));
        }
        let answer = self.create(self.context, FILM, wanted, token).await?;
        self.heed(Step::Film, answer.status)?;
        let given = |tag| value(answer.data.as_ref(), tag);
        let other = |tag, wanted: &str| given(tag).is_some_and(|v| !v.eq_ignore_ascii_case(wanted));
        if other(tags::FILM_SIZE_ID, size) || other(tags::FILM_ORIENTATION, orientation) {
            return Err(Error::OtherFilm);
        }
        let image = referenced(answer.data.as_ref(), tags::REFERENCED_IMAGE_BOX_SEQUENCE);
        Ok((
            answer.sop_instance.ok_or(Error::Answer)?,
            image.ok_or(Error::Answer)?,
        ))
    }

    /// What the printer has reported by itself.
    fn heed_events(&mut self) -> Result<(), Error> {
        let events: Vec<Event> = self.session.events().collect();
        for event in events {
            let data = event.data.as_ref();
            let info = |tag| term(&value(data, tag).unwrap_or_default());
            match (event.sop_class.as_str(), event.kind) {
                (uids::PRINTER, 2) => {
                    let info = info(tags::PRINTER_STATUS_INFO);
                    self.notes.insert(Note::Warning(info));
                }
                (uids::PRINTER, 3) => {
                    return Err(Error::PrinterFailed(info(tags::PRINTER_STATUS_INFO)));
                }
                (JOB, kind) => {
                    let job = self.jobs.iter_mut().find(|j| j.uid == event.sop_instance);
                    let Some(job) = job else {
                        continue;
                    };
                    match kind {
                        3 => job.state = Some(Printed::Done),
                        4 => return Err(Error::JobFailed(info(tags::EXECUTION_STATUS_INFO))),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Asks about each job that is not done.
    async fn look_after_jobs(&mut self, token: &CancellationToken) -> Result<(), Error> {
        self.heed_events()?;
        if !self.session.accepts(JOB) {
            return Ok(());
        }
        for at in 0..self.jobs.len() {
            if self.jobs[at].state != Some(Printed::Working) {
                continue;
            }
            let call = Call {
                service: Service::Get,
                context: JOB,
                sop_class: JOB,
                sop_instance: Some(&self.jobs[at].uid),
                attributes: &[tags::EXECUTION_STATUS, tags::EXECUTION_STATUS_INFO],
                data: None,
            };
            let answer = self.session.call(&call, token).await?;
            let about = |tag| value(answer.data.as_ref(), tag).unwrap_or_default();
            self.jobs[at].state = match about(tags::EXECUTION_STATUS).as_str() {
                "FAILURE" => {
                    return Err(Error::JobFailed(term(&about(tags::EXECUTION_STATUS_INFO))));
                }
                "DONE" => Some(Printed::Done),
                "PENDING" | "PRINTING" => Some(Printed::Working),
                // Some forget a job as soon as it is done.
                _ => None,
            };
        }
        self.heed_events()
    }

    fn printed(&self) -> Printed {
        let is = |state| move |job: &Queued| job.state == state;
        match () {
            () if !self.session.accepts(JOB) => Printed::Unknown,
            () if self.jobs.iter().any(is(Some(Printed::Working))) => Printed::Working,
            () if self.jobs.iter().all(is(Some(Printed::Done))) => Printed::Done,
            () => Printed::Unknown,
        }
    }

    /// Until all is printed, but not for longer than `most`.
    async fn wait(&mut self, most: Duration, token: &CancellationToken) -> Result<(), Error> {
        let start = Instant::now();
        loop {
            self.look_after_jobs(token).await?;
            if self.printed() != Printed::Working || start.elapsed() >= most {
                return Ok(());
            }
            tokio::select! {
                () = token.cancelled() => return Err(Error::Cancelled),
                () = tokio::time::sleep(PAUSE.min(most)) => {}
            }
        }
    }
}

/// The page as the only image of its film.
fn image_box(page: Page, color: Color) -> Result<InMemDicomObject, Error> {
    let [columns, rows] = page.size.map(|n| u16::try_from(n).ok().filter(|n| *n > 0));
    let (Some(columns), Some(rows)) = (columns, rows) else {
        return Err(Error::Page);
    };
    let count = usize::from(columns) * usize::from(rows);
    let (samples, sequence) = match color {
        Color::Grey => (1, tags::BASIC_GRAYSCALE_IMAGE_SEQUENCE),
        Color::Rgb => (3, tags::BASIC_COLOR_IMAGE_SEQUENCE),
    };
    if page.dots.len() != count * usize::from(samples) {
        return Err(Error::Page);
    }
    // Colours go one plane after the other, PS3.3 C.13.5.
    let mut dots = match color {
        Color::Grey => page.dots,
        Color::Rgb => {
            let mut planes = Vec::with_capacity(page.dots.len() + 1);
            for plane in 0..3 {
                planes.extend(page.dots.iter().skip(plane).step_by(3));
            }
            planes
        }
    };
    if dots.len() % 2 == 1 {
        dots.push(0);
    }
    let mut image = InMemDicomObject::from_element_iter([
        number(tags::SAMPLES_PER_PIXEL, samples),
        text(tags::PHOTOMETRIC_INTERPRETATION, VR::CS, color.term()),
        number(tags::ROWS, rows),
        number(tags::COLUMNS, columns),
        number(tags::BITS_ALLOCATED, 8),
        number(tags::BITS_STORED, 8),
        number(tags::HIGH_BIT, 7),
        number(tags::PIXEL_REPRESENTATION, 0),
        DataElement::new(tags::PIXEL_DATA, VR::OB, PrimitiveValue::U8(dots.into())),
    ]);
    if color == Color::Rgb {
        image.put(number(tags::PLANAR_CONFIGURATION, 1));
    }
    let mut data = InMemDicomObject::from_element_iter([
        number(tags::IMAGE_BOX_POSITION, 1),
        text(tags::POLARITY, VR::CS, "NORMAL"),
        item(sequence, image),
    ]);
    if let Some(width) = page.width {
        let width = format!("{width:.3}");
        data.put(text(tags::REQUESTED_IMAGE_SIZE, VR::DS, &width));
        let or = tags::REQUESTED_DECIMATE_CROP_BEHAVIOR;
        data.put(text(or, VR::CS, "FAIL"));
    }
    Ok(data)
}

impl Job {
    /// Connects and begins a film session. Nothing is printed yet.
    pub fn open(printer: &Printer, stop: Stop) -> Result<Self, Failed> {
        let begin = || {
            let client = printer.client()?;
            let worker = Worker::new(stop)?;
            let talk = worker.run(async |token| Talk::begin(printer, &client, token).await)?;
            Ok((worker, talk))
        };
        match begin() {
            Ok((worker, talk)) => Ok(Self {
                worker,
                talk: Some(talk),
                accepted: 0,
            }),
            Err(error) => Err(Failed {
                accepted: 0,
                unsure: false,
                error,
            }),
        }
    }

    /// Ends the association. What was accepted stays with the printer.
    fn fail(&mut self, error: Error) -> Failed {
        let mut unsure = false;
        if let Some(talk) = self.talk.take() {
            // A refusal is an answer.
            unsure = talk.asked;
            let bye = async |_: &CancellationToken| {
                talk.session.abort().await;
                Ok(())
            };
            let _ = self.worker.run(bye);
        }
        Failed {
            accepted: self.accepted,
            unsure,
            error,
        }
    }

    /// Prints a film. When it fails, the job is over.
    pub fn page(&mut self, page: Page) -> Result<(), Failed> {
        let Some(talk) = &mut self.talk else {
            return Err(self.fail(Error::Cancelled));
        };
        match self.worker.run(async |token| talk.page(page, token).await) {
            Ok(()) => {
                self.accepted += 1;
                Ok(())
            }
            Err(e) => Err(self.fail(e)),
        }
    }

    pub fn accepted(&self) -> usize {
        self.accepted
    }

    /// Waits for the printer for at most `wait`, if it tells how far it is, and ends the job.
    pub fn finish(mut self, wait: Duration) -> Result<Done, Failed> {
        let Some(talk) = &mut self.talk else {
            return Err(self.fail(Error::Cancelled));
        };
        let waited = self.worker.run(async |token| talk.wait(wait, token).await);
        match waited {
            // Everything has been given away, so there is nothing to stop any more. When the
            // connection breaks now, nobody knows what becomes of the pages.
            Ok(()) | Err(Error::Cancelled | Error::Network(_)) => {}
            Err(e) => return Err(self.fail(e)),
        }
        let mut done = Done {
            pages: self.accepted,
            printed: talk.printed(),
            notes: talk.notes.iter().cloned().collect(),
        };
        match waited {
            Ok(()) => {
                if let Some(talk) = self.talk.take() {
                    let bye = async |_: &CancellationToken| {
                        talk.session.release().await;
                        Ok(())
                    };
                    let _ = self.worker.run(bye);
                }
            }
            Err(e) => {
                if done.printed == Printed::Done || matches!(e, Error::Network(_)) {
                    done.printed = Printed::Unknown;
                }
                self.fail(e);
            }
        }
        Ok(done)
    }
}

impl Drop for Job {
    /// Whoever leaves it tells the printer, which then forgets a film that is not complete.
    fn drop(&mut self) {
        if self.talk.is_some() {
            self.fail(Error::Cancelled);
        }
    }
}
