//! Writing films with Windows Media Foundation.

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::core::{GUID, HRESULT, HSTRING, Interface, s, w};

use crate::encode::Shape;
use crate::mf::{Com, Create, Platform, created, find, system};
use crate::picture::Matrix;
use crate::{Result, VideoError};

type CreateWriter =
    unsafe extern "system" fn(*const u16, *mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT;
type CreateBuffer = unsafe extern "system" fn(u32, *mut *mut c_void) -> HRESULT;
type Enumerate = unsafe extern "system" fn(
    GUID,
    u32,
    *const MFT_REGISTER_TYPE_INFO,
    *const MFT_REGISTER_TYPE_INFO,
    *mut *mut *mut c_void,
    *mut u32,
) -> HRESULT;

#[derive(Clone, Copy)]
struct Functions {
    create_writer: CreateWriter,
    create_buffer: CreateBuffer,
    create_sample: Create,
    enumerate: Enumerate,
}

impl Functions {
    fn load() -> Option<Self> {
        let platform = w!("mfplat.dll");
        // SAFETY: the types are those of the Windows SDK for these names.
        unsafe {
            Some(Self {
                create_writer: std::mem::transmute::<crate::mf::Any, CreateWriter>(find(
                    w!("mfreadwrite.dll"),
                    s!("MFCreateSinkWriterFromURL"),
                )?),
                create_buffer: std::mem::transmute::<crate::mf::Any, CreateBuffer>(find(
                    platform,
                    s!("MFCreateMemoryBuffer"),
                )?),
                create_sample: std::mem::transmute::<crate::mf::Any, Create>(find(
                    platform,
                    s!("MFCreateSample"),
                )?),
                enumerate: std::mem::transmute::<crate::mf::Any, Enumerate>(find(
                    platform,
                    s!("MFTEnumEx"),
                )?),
            })
        }
    }
}

/// Without the libraries there is no encoder either.
fn start() -> Result<(Com, Platform, Functions)> {
    let com = Com::start()?;
    let platform = Platform::start().map_err(|e| match e {
        VideoError::NoMediaFoundation => VideoError::NoEncoder,
        e => e,
    })?;
    let functions = Functions::load().ok_or(VideoError::NoEncoder)?;
    Ok((com, platform, functions))
}

/// Looks for the encoder on a thread of its own, because the one of the window has another
/// kind of COM.
pub(crate) fn available() -> Result<()> {
    let look = || {
        let (_com, _platform, functions) = start()?;
        let kind = |subtype| MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: subtype,
        };
        let (from, to) = (kind(MFVideoFormat_NV12), kind(MFVideoFormat_H264));
        let (mut list, mut count) = (std::ptr::null_mut(), 0);
        // SAFETY: the pointers are to locals that outlive the call. The list and each object
        // in it are ours afterwards.
        unsafe {
            (functions.enumerate)(
                MFT_CATEGORY_VIDEO_ENCODER,
                MFT_ENUM_FLAG_SYNCMFT.0 as u32,
                &from,
                &to,
                &mut list,
                &mut count,
            )
            .ok()
            .map_err(system)?;
            if !list.is_null() {
                for i in 0..count as usize {
                    let raw = list.add(i).read();
                    if !raw.is_null() {
                        drop(IMFActivate::from_raw(raw));
                    }
                }
                CoTaskMemFree(Some(list.cast()));
            }
        }
        if count == 0 {
            return Err(VideoError::NoEncoder);
        }
        Ok(())
    };
    let thread = std::thread::Builder::new().name("video-encoder".into());
    let thread = thread.spawn(look).map_err(|_| VideoError::Panicked)?;
    thread.join().unwrap_or(Err(VideoError::Panicked))
}

/// How often a film with one picture is written again.
const AGAIN: usize = 4;

/// What it takes to write a film with one picture again.
struct Again {
    path: PathBuf,
    /// The first picture, as long as there is no other one.
    alone: Option<Vec<u8>>,
}

/// The fields are dropped in this order.
pub(crate) struct Writer {
    writer: IMFSinkWriter,
    stream: u32,
    shape: Shape,
    count: u32,
    again: Box<Again>,
    functions: Functions,
    _platform: Platform,
    _com: Com,
}

fn no_encoder(e: windows::core::Error) -> VideoError {
    match e.code() {
        MF_E_TOPO_CODEC_NOT_FOUND | MF_E_INVALIDMEDIATYPE => VideoError::NoEncoder,
        _ => VideoError::Encoder(e.code().0 as u32),
    }
}

fn failed(e: windows::core::Error) -> VideoError {
    VideoError::Encoder(e.code().0 as u32)
}

impl Writer {
    pub fn create(path: &Path, shape: Shape) -> Result<Self> {
        let (com, platform, functions) = start()?;
        let name = HSTRING::from(path);
        let pair = |a: u32, b: u32| u64::from(a) << 32 | u64::from(b);
        let matrix = match Matrix::assumed(shape.height) {
            Matrix::Bt601 => MFVideoTransferMatrix_BT601,
            Matrix::Bt709 => MFVideoTransferMatrix_BT709,
        };
        let rate = pair((shape.rate * 1000.0).round() as u32, 1000);
        let kind = |subtype: &GUID| -> windows::core::Result<IMFMediaType> {
            let kind: IMFMediaType = created(|out| unsafe { (platform.0.create_media_type)(out) })?;
            // SAFETY: calls on a valid object, with pointers to constants.
            unsafe {
                kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                kind.SetGUID(&MF_MT_SUBTYPE, subtype)?;
                kind.SetUINT64(&MF_MT_FRAME_SIZE, pair(shape.width, shape.height))?;
                kind.SetUINT64(&MF_MT_FRAME_RATE, rate)?;
                kind.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
                kind.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                kind.SetUINT32(&MF_MT_YUV_MATRIX, matrix.0 as u32)?;
                kind.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
            }
            Ok(kind)
        };
        // SAFETY: the name ends with 0 and outlives the call, and the objects are valid.
        unsafe {
            let writer: IMFSinkWriter = created(|out| {
                let none = std::ptr::null_mut();
                (functions.create_writer)(name.as_ptr(), none, none, out)
            })
            .map_err(failed)?;
            let output = kind(&MFVideoFormat_H264).map_err(failed)?;
            output
                .SetUINT32(&MF_MT_AVG_BITRATE, shape.bits_per_second())
                .and_then(|()| {
                    output.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)
                })
                // Every picture stands for itself, as Horos has it: neighbours have little in
                // common, and any of them is there at once.
                .and_then(|()| output.SetUINT32(&MF_MT_MAX_KEYFRAME_SPACING, 1))
                .map_err(failed)?;
            let stream = writer.AddStream(&output).map_err(no_encoder)?;
            let input = kind(&MFVideoFormat_NV12).map_err(failed)?;
            input
                .SetUINT32(&MF_MT_DEFAULT_STRIDE, shape.width)
                .map_err(failed)?;
            // Without pictures that need a later one: the file would begin with an empty place,
            // because Windows moves all of them by one and writes no list of edits.
            // Any object with attributes will do for the wish.
            let wish: IMFMediaType =
                created(|out| (platform.0.create_media_type)(out)).map_err(failed)?;
            wish.SetUINT32(&CODECAPI_AVEncMPVDefaultBPictureCount, 0)
                .and_then(|()| wish.SetUINT32(&CODECAPI_AVEncMPVGOPSize, 1))
                .map_err(failed)?;
            writer
                .SetInputMediaType(stream, &input, &wish)
                .or_else(|_| writer.SetInputMediaType(stream, &input, None))
                .map_err(no_encoder)?;
            writer.BeginWriting().map_err(failed)?;
            Ok(Self {
                writer,
                stream,
                shape,
                count: 0,
                again: Box::new(Again {
                    path: path.to_path_buf(),
                    alone: None,
                }),
                functions,
                _platform: platform,
                _com: com,
            })
        }
    }

    pub fn picture(&mut self, nv12: &[u8]) -> Result<()> {
        let length = nv12.len() as u32;
        let (from, to) = (self.shape.time(self.count), self.shape.time(self.count + 1));
        // SAFETY: the buffer has room for `length` bytes and is written between Lock and
        // Unlock only.
        unsafe {
            let buffer: IMFMediaBuffer =
                created(|out| (self.functions.create_buffer)(length, out)).map_err(failed)?;
            let mut start = std::ptr::null_mut();
            buffer.Lock(&mut start, None, None).map_err(failed)?;
            if !start.is_null() {
                start.copy_from_nonoverlapping(nv12.as_ptr(), nv12.len());
            }
            buffer.Unlock().map_err(failed)?;
            buffer.SetCurrentLength(length).map_err(failed)?;
            let sample: IMFSample =
                created(|out| (self.functions.create_sample)(out)).map_err(failed)?;
            sample
                .AddBuffer(&buffer)
                .and_then(|()| sample.SetSampleTime(from))
                .and_then(|()| sample.SetSampleDuration(to - from))
                .and_then(|()| self.writer.WriteSample(self.stream, &sample))
                .map_err(failed)?;
        }
        self.again.alone = (self.count == 0).then(|| nv12.to_vec());
        self.count += 1;
        Ok(())
    }

    /// Waits until all is in the file.
    ///
    /// Now and then Windows says of a film with one picture that no picture has arrived. Then
    /// it is written again.
    pub fn finish(mut self) -> Result<()> {
        for _ in 0..AGAIN {
            // SAFETY: a call on a valid object.
            match unsafe { self.writer.Finalize() } {
                Err(e) if e.code() == MF_E_SINK_NO_SAMPLES_PROCESSED => {}
                done => return done.map_err(failed),
            }
            let Some(picture) = self.again.alone.take() else {
                return Err(failed(MF_E_SINK_NO_SAMPLES_PROCESSED.into()));
            };
            let (path, shape) = (std::mem::take(&mut self.again.path), self.shape);
            // It has the file open.
            drop(self);
            self = Self::create(&path, shape)?;
            self.picture(&picture)?;
        }
        // SAFETY: a call on a valid object.
        unsafe { self.writer.Finalize() }.map_err(failed)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use viewer_dicom_core::EncodedStream;

    use super::*;
    use crate::decoder::Decoder;
    use crate::encode::{Encoder, can_encode, written};
    use crate::film::FilmInfo;
    use crate::mf::Reader;
    use crate::mp4::FilmStream;
    use crate::picture::Picture;
    use crate::probe::{Codec, Container};

    macro_rules! say {
        ($($t:tt)*) => {{ let _ = writeln!(std::io::stderr(), $($t)*); }};
    }

    /// A ramp with fine lines, and above them the number in eight fields.
    fn picture(shape: &Shape, number: u32) -> Vec<u8> {
        let (width, height) = (shape.width, shape.height);
        let mut rgb = Vec::with_capacity((width * height * 3) as usize);
        for y in 0..height {
            for x in 0..width {
                let field = 7 - x * 8 / width;
                let v = match () {
                    () if y < height / 8 => (number >> field & 1) * 255,
                    () if (y + number * 7).is_multiple_of(32) => 230,
                    () => x * 200 / width,
                };
                rgb.extend([v as u8; 3]);
            }
        }
        rgb
    }

    #[test]
    fn films_come_back_as_they_were() {
        if let Err(e) = can_encode() {
            assert_eq!(e, VideoError::NoEncoder);
            say!("WRITING FILMS NOT TESTED: {e}");
            return;
        }
        for (width, height, rate, count) in [
            (512, 512, 10.0, 24),
            (642, 482, 25.0, 60),
            (64, 64, 1.0, 5),
            (1920, 1080, 30.0, 12),
            (512, 512, 7.5, 1),
        ] {
            let shape = Shape {
                width,
                height,
                rate,
            };
            // Windows sometimes loses the only picture of a film.
            for _ in 0..if count == 1 { 25 } else { 1 } {
                if let Err(e) = there_and_back(shape, count) {
                    panic!("{shape:?}: {e}");
                }
            }
        }
    }

    fn there_and_back(shape: Shape, count: u32) -> std::result::Result<(), String> {
        let text = |e: VideoError| e.to_string();
        let name = format!("film \u{e4} {}-{}.mp4", std::process::id(), shape.width);
        let path = std::env::temp_dir().join(name);
        let mut film = Encoder::create(&path, shape).map_err(text)?;
        for i in 0..count {
            film.picture(&picture(&shape, i)).map_err(text)?;
        }
        film.finish().map_err(text)?;
        let found = written(&path).map_err(text)?;
        let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
        std::fs::remove_file(&path).map_err(|e| e.to_string())?;
        say!("{shape:?}: {found:?}, {} bytes", bytes.len());
        let seconds = f64::from(count) / shape.rate;
        if found.pictures != count
            || (found.width, found.height) != (shape.width, shape.height)
            || (found.seconds - seconds).abs() > 0.01
            || !found.is_even(shape.rate)
            || found.whole != count
        {
            return Err("the tables are wrong".into());
        }

        let info = FilmInfo {
            codec: Codec::H264,
            container: Container::Mp4,
            width: shape.width,
            height: shape.height,
            declared: count,
            cut_off: false,
        };
        let stream = EncodedStream::from_bytes(bytes);
        let stream = FilmStream::new(stream, &info, &|| Ok(())).map_err(text)?;
        let mut reader = Reader::open(stream, &info).map_err(text)?;
        let (mut largest, mut worst) = (0.0f64, 0);
        for i in 0..count {
            let raw = reader.picture().map_err(text)?.ok_or("too few pictures")?;
            let late = raw.time - shape.time(i);
            if late.abs() > 10_000 {
                return Err(format!("picture {i} is {late} units late"));
            }
            let back = Picture::from_nv12(&raw.data, &raw.layout).map_err(text)?;
            let (back, wanted) = (back.to_rgba(), picture(&shape, i));
            let pairs = back
                .as_chunks::<4>()
                .0
                .iter()
                .zip(wanted.as_chunks::<3>().0);
            let off = pairs.map(|(b, w)| b[0].abs_diff(w[0]));
            let mean =
                off.clone().map(f64::from).sum::<f64>() / f64::from(info.width * info.height);
            largest = largest.max(mean);
            worst = worst.max(off.max().unwrap_or(0));
        }
        if reader.picture().map_err(text)?.is_some() {
            return Err("too many pictures".into());
        }
        say!("{shape:?}: off by {largest:.2} of 255 on average, {worst} at most");
        if largest > 3.0 {
            return Err(format!("the pictures are off by {largest}"));
        }
        Ok(())
    }
}
