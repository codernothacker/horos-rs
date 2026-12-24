//! Windows Media Foundation, the only part that needs Windows.
//!
//! Its functions are looked up when a film is opened. Linked in the usual way
//! they would keep the whole program from starting on Windows N, which does
//! not have the libraries.

use std::ffi::c_void;
use std::sync::{Arc, Mutex, PoisonError};

use windows::Win32::Foundation::{E_FAIL, E_NOTIMPL, E_POINTER, S_FALSE, S_OK};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize, ISequentialStream_Impl, IStream,
    IStream_Impl, LOCKTYPE, STATFLAG, STATSTG, STGC, STGTY_STREAM, STREAM_SEEK, STREAM_SEEK_CUR,
    STREAM_SEEK_END, STREAM_SEEK_SET,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::core::{GUID, HRESULT, Interface, PCSTR, PCWSTR, Ref, implement, s, w};

use crate::decoder::{Decoder, Packet, RawPicture};
use crate::film::FilmInfo;
use crate::picture::{Layout, Matrix};
use crate::probe::{Codec, Container};
use crate::stream::FilmStream;
use crate::{Result, VideoError};

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const ALL: u32 = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
/// Answers in a row without a picture before the decoder is given up.
const MAX_EMPTY: u32 = 100_000;

fn system(e: windows::core::Error) -> VideoError {
    VideoError::System(e.code().0 as u32)
}

// ------------------------------------------------------- the libraries

type Create = unsafe extern "system" fn(*mut *mut c_void) -> HRESULT;
type CreateFrom = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT;
type CreateReader =
    unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT;

#[derive(Clone, Copy)]
struct Functions {
    startup: unsafe extern "system" fn(u32, u32) -> HRESULT,
    shutdown: unsafe extern "system" fn() -> HRESULT,
    create_media_type: Create,
    create_byte_stream: CreateFrom,
    create_reader: CreateReader,
}

impl Functions {
    /// `None` when Windows does not have them. The libraries stay loaded.
    fn load() -> Option<Self> {
        type Any = unsafe extern "system" fn() -> isize;
        let find = |library: PCWSTR, name: PCSTR| -> Option<Any> {
            // SAFETY: both strings are constants that end with 0. Only the
            // folder of the system is searched.
            unsafe {
                let library = LoadLibraryExW(library, None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
                GetProcAddress(library, name)
            }
        };
        let platform = w!("mfplat.dll");
        // SAFETY: the types are those of the Windows SDK for these names.
        unsafe {
            Some(Self {
                startup: std::mem::transmute::<Any, unsafe extern "system" fn(u32, u32) -> HRESULT>(
                    find(platform, s!("MFStartup"))?,
                ),
                shutdown: std::mem::transmute::<Any, unsafe extern "system" fn() -> HRESULT>(find(
                    platform,
                    s!("MFShutdown"),
                )?),
                create_media_type: std::mem::transmute::<Any, Create>(find(
                    platform,
                    s!("MFCreateMediaType"),
                )?),
                create_byte_stream: std::mem::transmute::<Any, CreateFrom>(find(
                    platform,
                    s!("MFCreateMFByteStreamOnStream"),
                )?),
                create_reader: std::mem::transmute::<Any, CreateReader>(find(
                    w!("mfreadwrite.dll"),
                    s!("MFCreateSourceReaderFromByteStream"),
                )?),
            })
        }
    }
}

/// Takes over what a function has created.
fn created<T: Interface>(f: impl FnOnce(*mut *mut c_void) -> HRESULT) -> windows::core::Result<T> {
    let mut raw = std::ptr::null_mut();
    f(&mut raw).ok()?;
    if raw.is_null() {
        return Err(E_POINTER.into());
    }
    // SAFETY: the function has succeeded, so this is an object of the type in
    // its documentation, with a reference that is now ours.
    Ok(unsafe { T::from_raw(raw) })
}

/// COM on this thread. Fields of [`Reader`] that need it come before it.
struct Com;

impl Com {
    fn start() -> Result<Self> {
        // SAFETY: called on a thread of our own, ended on it by `drop`.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .map_err(system)?;
        Ok(Self)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: once for the call in `start`, on the same thread.
        unsafe { CoUninitialize() };
    }
}

struct Platform(Functions);

impl Platform {
    fn start() -> Result<Self> {
        let functions = Functions::load().ok_or(VideoError::NoMediaFoundation)?;
        // SAFETY: no preconditions. Ended by `drop`.
        match unsafe { (functions.startup)(MF_VERSION, MFSTARTUP_LITE) } {
            S_OK => Ok(Self(functions)),
            // What the documentation says for Windows N.
            E_NOTIMPL => Err(VideoError::NoMediaFoundation),
            e => Err(VideoError::System(e.0 as u32)),
        }
    }
}

impl Drop for Platform {
    fn drop(&mut self) {
        // SAFETY: once for the call in `start`.
        let _ = unsafe { (self.0.shutdown)() };
    }
}

// ---------------------------------------------------------- the stream

/// The film in the DICOM file, read where the system wants it.
#[implement(IStream)]
struct Stream {
    data: Arc<FilmStream>,
    position: Mutex<u64>,
}

impl ISequentialStream_Impl for Stream_Impl {
    fn Read(&self, out: *mut c_void, count: u32, read: *mut u32) -> HRESULT {
        if out.is_null() {
            return E_POINTER;
        }
        // SAFETY: the caller gives a buffer of `count` bytes, and nobody else
        // uses it during the call.
        let buffer = unsafe {
            out.cast::<u8>().write_bytes(0, count as usize);
            std::slice::from_raw_parts_mut(out.cast::<u8>(), count as usize)
        };
        let mut position = self.position.lock().unwrap_or_else(PoisonError::into_inner);
        let Ok(done) = self.data.read_at(*position, buffer) else {
            return E_FAIL;
        };
        *position += done as u64;
        if !read.is_null() {
            // SAFETY: not null, so it is valid for a write.
            unsafe { read.write(done as u32) };
        }
        if done < buffer.len() { S_FALSE } else { S_OK }
    }

    fn Write(&self, _: *const c_void, _: u32, _: *mut u32) -> HRESULT {
        E_NOTIMPL
    }
}

impl IStream_Impl for Stream_Impl {
    fn Seek(&self, by: i64, origin: STREAM_SEEK, new: *mut u64) -> windows::core::Result<()> {
        let mut position = self.position.lock().unwrap_or_else(PoisonError::into_inner);
        let base = match origin {
            STREAM_SEEK_SET => 0,
            STREAM_SEEK_CUR => *position,
            STREAM_SEEK_END => self.data.len(),
            _ => return Err(E_NOTIMPL.into()),
        };
        *position = base.checked_add_signed(by).ok_or(E_FAIL)?;
        if !new.is_null() {
            // SAFETY: not null, so it is valid for a write.
            unsafe { new.write(*position) };
        }
        Ok(())
    }

    fn Stat(&self, out: *mut STATSTG, _: &STATFLAG) -> windows::core::Result<()> {
        if out.is_null() {
            return Err(E_POINTER.into());
        }
        let stat = STATSTG {
            r#type: STGTY_STREAM.0 as u32,
            cbSize: self.data.len(),
            ..STATSTG::default()
        };
        // SAFETY: not null, so it is valid for a write.
        unsafe { out.write(stat) };
        Ok(())
    }

    fn SetSize(&self, _: u64) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn CopyTo(
        &self,
        _: Ref<IStream>,
        _: u64,
        _: *mut u64,
        _: *mut u64,
    ) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Commit(&self, _: &STGC) -> windows::core::Result<()> {
        Ok(())
    }
    fn Revert(&self) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn LockRegion(&self, _: u64, _: u64, _: &LOCKTYPE) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn UnlockRegion(&self, _: u64, _: u64, _: u32) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Clone(&self) -> windows::core::Result<IStream> {
        let position = *self.position.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(Stream {
            data: Arc::clone(&self.data),
            position: Mutex::new(position),
        }
        .into())
    }
}

// ---------------------------------------------------------- the reader

/// Two readers of one stream: one gives the packets as they are, the other
/// decodes. The fields are dropped in this order.
pub(crate) struct Reader {
    pictures: IMFSourceReader,
    packets: Option<IMFSourceReader>,
    layout: Layout,
    size: (u32, u32),
    /// Jumps in a transport stream count from the first picture and not in
    /// the time that its packets have.
    origin: Option<i64>,
    _platform: Platform,
    _com: Com,
}

impl Reader {
    pub fn open(stream: FilmStream, info: &FilmInfo) -> Result<Self> {
        let com = Com::start()?;
        let platform = Platform::start()?;
        let functions = platform.0;
        let stream = Arc::new(stream);
        let packets = reader(&functions, &stream, info)?;
        let pictures = reader(&functions, &stream, info)?;
        let size = (info.width, info.height);
        // SAFETY: calls on valid objects, with pointers to constants.
        unsafe {
            let wanted: IMFMediaType =
                created(|out| (functions.create_media_type)(out)).map_err(system)?;
            wanted
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .and_then(|()| wanted.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12))
                .map_err(system)?;
            pictures
                .SetCurrentMediaType(VIDEO, None, &wanted)
                .map_err(|e| match e.code() {
                    MF_E_TOPO_CODEC_NOT_FOUND | MF_E_INVALIDMEDIATYPE | MF_E_UNSUPPORTED_FORMAT => {
                        VideoError::NoDecoder(info.codec)
                    }
                    _ => system(e),
                })?;
        }
        Ok(Self {
            layout: layout(&pictures, size)?,
            pictures,
            packets: Some(packets),
            size,
            origin: (info.container != Container::Mp4).then_some(i64::MAX),
            _platform: platform,
            _com: com,
        })
    }
}

/// A reader with the first video stream selected, after a look at its format.
fn reader(
    functions: &Functions,
    stream: &Arc<FilmStream>,
    info: &FilmInfo,
) -> Result<IMFSourceReader> {
    let unknown = || {
        VideoError::Unsupported(format!(
            "Windows cannot read {} in a container of the kind {}",
            info.codec, info.container
        ))
    };
    // The system looks at the content first, and at the declared type if that
    // is not enough.
    let kind = match (info.container, info.codec) {
        (Container::Mp4, _) => w!("video/mp4"),
        (Container::TransportStream | Container::ProgramStream, _) => w!("video/vnd.dlna.mpeg-tts"),
        (_, Codec::Mpeg2) => w!("video/mpeg"),
        (_, Codec::H264) => w!("video/h264"),
        (_, Codec::Hevc) => w!("video/hevc"),
    };
    let open = |kind: Option<PCWSTR>| -> windows::core::Result<IMFSourceReader> {
        let stream: IStream = Stream {
            data: Arc::clone(stream),
            position: Mutex::new(0),
        }
        .into();
        // SAFETY: the pointers are those of living objects, and the functions
        // take references of their own.
        unsafe {
            let bytes: IMFByteStream =
                created(|out| (functions.create_byte_stream)(stream.as_raw(), out))?;
            if let Some(kind) = kind {
                let attributes: IMFAttributes = bytes.cast()?;
                attributes.SetString(&MF_BYTESTREAM_CONTENT_TYPE, kind)?;
            }
            created(|out| (functions.create_reader)(bytes.as_raw(), std::ptr::null_mut(), out))
        }
    };
    let reader = open(None)
        .or_else(|_| open(Some(kind)))
        .map_err(|e| match e.code() {
            MF_E_UNSUPPORTED_BYTESTREAM_TYPE => unknown(),
            // Every kind of damage gives another code.
            code => VideoError::Damaged(format!("it cannot be opened (0x{:08X})", code.0)),
        })?;
    // SAFETY: calls on a valid object.
    let native = unsafe {
        reader
            .SetStreamSelection(ALL, false)
            .and_then(|()| reader.SetStreamSelection(VIDEO, true))
            .and_then(|()| reader.GetNativeMediaType(VIDEO, 0))
    };
    let native = native.map_err(|_| VideoError::Damaged("it has no pictures".into()))?;
    // SAFETY: as before.
    let (subtype, size, turned) = unsafe {
        (
            native.GetGUID(&MF_MT_SUBTYPE).map_err(system)?,
            native.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0),
            native.GetUINT32(&MF_MT_VIDEO_ROTATION).unwrap_or(0),
        )
    };
    let fits: &[GUID] = match info.codec {
        Codec::Mpeg2 => &[MFVideoFormat_MPEG2],
        Codec::H264 => &[MFVideoFormat_H264, MFVideoFormat_H264_ES],
        Codec::Hevc => &[
            MFVideoFormat_HEVC,
            MFVideoFormat_HEVC_ES,
            MFVideoFormat_H265,
        ],
    };
    if !fits.contains(&subtype) {
        return Err(VideoError::Mismatch(format!(
            "it is not coded as {}",
            info.codec
        )));
    }
    if turned != 0 {
        return Err(VideoError::Unsupported(
            "a picture that is to be turned".into(),
        ));
    }
    // Before anything is decoded, as far as the container tells. It may count
    // the filling at the right and at the bottom.
    let (width, height) = ((size >> 32) as u32, size as u32);
    if size != 0 {
        check_size((width, height), (info.width, info.height), 16)?;
    }
    Ok(reader)
}

fn check_size(found: (u32, u32), expected: (u32, u32), room: u32) -> Result<()> {
    let fits = |f: u32, e: u32| f >= e && f - e < room;
    if fits(found.0, expected.0) && fits(found.1, expected.1) {
        return Ok(());
    }
    Err(VideoError::Mismatch(format!(
        "it has {} x {} pixels, the header says {} x {}",
        found.0, found.1, expected.0, expected.1
    )))
}

/// How decoded pictures are laid out now.
fn layout(reader: &IMFSourceReader, size: (u32, u32)) -> Result<Layout> {
    // SAFETY: calls on valid objects; the blob goes into a buffer of its size.
    unsafe {
        let kind = reader.GetCurrentMediaType(VIDEO).map_err(system)?;
        let frame = kind.GetUINT64(&MF_MT_FRAME_SIZE).map_err(system)?;
        let (coded_width, coded_height) = ((frame >> 32) as u32, frame as u32);
        let stride = match kind.GetUINT32(&MF_MT_DEFAULT_STRIDE) {
            Ok(stride) => usize::try_from(stride as i32)
                .map_err(|_| VideoError::Damaged("the layout of the pictures".into()))?,
            Err(_) => coded_width as usize,
        };
        // MFVideoArea: a fraction and a whole number for each of the two
        // offsets, then width and height.
        let mut area = [0; 16];
        let visible = kind
            .GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, &mut area, None)
            .is_ok();
        let [left, top, width, height] = if visible {
            let short = |i| u32::from(u16::from_le_bytes([area[i], area[i + 1]]));
            let long = |i| u32::from_le_bytes([area[i], area[i + 1], area[i + 2], area[i + 3]]);
            [short(2), short(6), long(8), long(12)]
        } else {
            [0, 0, coded_width, coded_height]
        };
        let matrix = match kind.GetUINT32(&MF_MT_YUV_MATRIX).map(|v| v as i32) {
            Err(_) => Matrix::assumed(size.1),
            Ok(m) if m == MFVideoTransferMatrix_Unknown.0 => Matrix::assumed(size.1),
            Ok(m) if m == MFVideoTransferMatrix_BT601.0 => Matrix::Bt601,
            Ok(m) if m == MFVideoTransferMatrix_BT709.0 => Matrix::Bt709,
            Ok(_) => return Err(VideoError::Unsupported("this colour space".into())),
        };
        let range = kind
            .GetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE)
            .map_or(MFNominalRange_Unknown.0, |v| v as i32);
        let full_range = range == MFNominalRange_0_255.0;
        if !full_range && range != MFNominalRange_Unknown.0 && range != MFNominalRange_16_235.0 {
            return Err(VideoError::Unsupported("this range of brightness".into()));
        }
        let layout = Layout {
            stride,
            coded_height,
            left,
            top,
            width,
            height,
            matrix,
            full_range,
        }
        .without_padding(size.0, size.1);
        check_size((layout.width, layout.height), size, 1)?;
        Ok(layout)
    }
}

enum Read {
    End,
    Sample(IMFSample, i64),
}

/// The next sample. `changed` is called when the format is another one now.
fn read(reader: &IMFSourceReader, mut changed: impl FnMut() -> Result<()>) -> Result<Read> {
    for _ in 0..MAX_EMPTY {
        let (mut flags, mut time, mut sample) = (0, 0, None);
        // SAFETY: the pointers are to locals that outlive the call.
        unsafe {
            reader.ReadSample(
                VIDEO,
                0,
                None,
                Some(&mut flags),
                Some(&mut time),
                Some(&mut sample),
            )
        }
        .map_err(system)?;
        let has = |f: MF_SOURCE_READER_FLAG| flags & f.0 as u32 != 0;
        if has(MF_SOURCE_READERF_ERROR) {
            return Err(VideoError::System(E_FAIL.0 as u32));
        }
        if has(MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED) {
            changed()?;
        }
        if let Some(sample) = sample {
            return Ok(Read::Sample(sample, time));
        }
        if has(MF_SOURCE_READERF_ENDOFSTREAM) {
            return Ok(Read::End);
        }
    }
    Err(VideoError::TimedOut)
}

impl Decoder for Reader {
    fn packet(&mut self) -> Result<Option<Packet>> {
        let Some(reader) = &self.packets else {
            return Ok(None);
        };
        match read(reader, || Ok(()))? {
            Read::End => {
                self.packets = None;
                Ok(None)
            }
            Read::Sample(sample, _) => {
                // SAFETY: calls on a valid object.
                let packet = unsafe {
                    Packet {
                        time: sample.GetSampleTime().ok(),
                        key: sample
                            .GetUINT32(&MFSampleExtension_CleanPoint)
                            .is_ok_and(|v| v != 0),
                    }
                };
                if let (Some(origin), Some(time)) = (&mut self.origin, packet.time) {
                    *origin = time.min(*origin);
                }
                Ok(Some(packet))
            }
        }
    }

    fn seek(&mut self, time: Option<i64>) -> Result<()> {
        self.packets = None;
        let time = time.map_or(0, |t| t.saturating_sub(self.origin.unwrap_or(0)).max(0));
        let position = PROPVARIANT::from(time);
        // SAFETY: an all-zero GUID means units of 100 ns, and the position is
        // of the type that belongs to it.
        unsafe {
            self.pictures
                .SetCurrentPosition(&GUID::zeroed(), &position)
                .map_err(system)
        }
    }

    fn picture(&mut self) -> Result<Option<RawPicture>> {
        let (pictures, size) = (&self.pictures, self.size);
        let current = &mut self.layout;
        let next = read(pictures, || {
            *current = layout(pictures, size)?;
            Ok(())
        })?;
        let Read::Sample(sample, time) = next else {
            return Ok(None);
        };
        // SAFETY: the buffer is read only between Lock and Unlock, and only
        // its stated length.
        unsafe {
            let corrupt = sample
                .GetUINT32(&MFSampleExtension_FrameCorruption)
                .is_ok_and(|v| v != 0);
            let buffer = sample.ConvertToContiguousBuffer().map_err(system)?;
            let (mut start, mut length) = (std::ptr::null_mut(), 0);
            buffer
                .Lock(&mut start, None, Some(&mut length))
                .map_err(system)?;
            let data = if start.is_null() {
                Vec::new()
            } else {
                std::slice::from_raw_parts(start, length as usize).to_vec()
            };
            buffer.Unlock().map_err(system)?;
            Ok(Some(RawPicture {
                time,
                corrupt,
                layout: self.layout.with_rows_of(data.len()),
                data,
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use viewer_dicom_core::EncodedStream;

    use super::*;

    macro_rules! say {
        ($($t:tt)*) => {{ let _ = writeln!(std::io::stderr(), $($t)*); }};
    }

    /// What the system makes of the films before anything of [`crate::Film`]
    /// touches it. The reader is a part of Windows also where the decoder is
    /// missing, so the packets are always checked.
    #[test]
    fn what_the_system_gives() {
        use Codec::*;
        use Container::*;
        let ts = include_bytes!("../films/h264_25.ts");
        let ps = include_bytes!("../films/mpeg2_29.mpg");
        // Jumps do not work with this one, because the reader guesses places.
        let mut long = ts.to_vec();
        for _ in 0..2000 {
            long.extend([0x47, 0x1F, 0xFF, 0x10]);
            long.extend([0xFF; 184]);
        }
        let films: [(&str, &[u8], Codec, Container); 6] = [
            (
                "h264.mp4",
                include_bytes!("../films/h264_25.mp4"),
                H264,
                Mp4,
            ),
            ("h264.ts", ts, H264, TransportStream),
            ("h264.ts, long", &long, H264, TransportStream),
            (
                "mpeg2.ts",
                include_bytes!("../films/mpeg2_25.ts"),
                Mpeg2,
                TransportStream,
            ),
            ("mpeg2.mpg", ps, Mpeg2, ProgramStream),
            (
                "hevc.mp4",
                include_bytes!("../films/hevc_25.mp4"),
                Hevc,
                Mp4,
            ),
        ];
        let mut wrong = Vec::new();
        for (name, film, codec, container) in films {
            if let Err(e) = look(name, film, codec, container) {
                say!("{name}: {e}");
                wrong.push(name);
            }
        }
        assert!(wrong.is_empty(), "{wrong:?}");
    }

    fn look(name: &str, film: &[u8], codec: Codec, container: Container) -> Result<(), String> {
        let info = FilmInfo {
            codec,
            container,
            width: 160,
            height: 90,
            declared: 60,
            cut_off: false,
        };
        let new = || {
            let data = EncodedStream::from_bytes(film.to_vec());
            FilmStream::new(data, codec, container).map_err(|e| e.to_string())
        };
        let _com = Com::start().map_err(|e| e.to_string())?;
        let platform = match Platform::start() {
            Ok(p) => p,
            Err(e) => {
                say!("{name}: NOT TESTED: {e}");
                return Ok(());
            }
        };
        let packets = match reader(&platform.0, &Arc::new(new()?), &info) {
            Ok(r) => packets(&r)?,
            Err(e @ VideoError::NoDecoder(_)) => {
                say!("{name}: NOT TESTED: {e}");
                return Ok(());
            }
            Err(e) => return Err(format!("as packets: {e}")),
        };
        let without = packets.iter().filter(|p| p.0.is_none()).count();
        let ends = (packets.first(), packets.last());
        say!(
            "{name}: {} packets, {without} without a time, {ends:?}",
            packets.len()
        );
        let count = packets.len();
        let mut problem = (count != 60).then(|| format!("{count} packets: {packets:?}"));
        let mut reader = match Reader::open(new()?, &info) {
            Ok(r) => r,
            Err(e @ VideoError::NoDecoder(_)) => {
                say!("{name}: PICTURES NOT TESTED: {e}");
                return problem.map_or(Ok(()), Err);
            }
            Err(e) => return Err(format!("decoder: {e}")),
        };
        let first = pictures(&mut reader, 100)?;
        let numbers: Vec<_> = first.iter().map(|p| p.1).collect();
        if numbers != (0..60).collect::<Vec<_>>() {
            problem = Some(format!("pictures {first:?}"));
        }
        if let (Some(origin), Some(p)) = (&mut reader.origin, first.first()) {
            *origin = p.0;
        }
        for at in [0, 13, 30, 58] {
            let Some(time) = first.get(at).map(|p| p.0) else {
                break;
            };
            reader.seek(Some(time)).map_err(|e| e.to_string())?;
            let found = pictures(&mut reader, 2)?;
            say!("{name}: a jump to {at} leads to {found:?}");
            // Whatever comes has the time that it had before.
            if found.iter().any(|p| !first.contains(p)) {
                problem = Some("another time after a jump".into());
            }
        }
        reader.seek(None).map_err(|e| e.to_string())?;
        if pictures(&mut reader, 1)? != first[..1] {
            problem = Some("the beginning is not found".into());
        }
        problem.map_or(Ok(()), Err)
    }

    type Found = (Option<i64>, bool, u32);

    fn packets(r: &IMFSourceReader) -> Result<Vec<Found>, String> {
        let mut out = Vec::new();
        loop {
            match read(r, || Ok(())).map_err(|e| e.to_string())? {
                Read::End => return Ok(out),
                // SAFETY: calls on a valid object.
                Read::Sample(s, _) => out.push(unsafe {
                    (
                        s.GetSampleTime().ok(),
                        s.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0,
                        s.GetTotalLength().unwrap_or(0),
                    )
                }),
            }
        }
    }

    /// Time and number of each picture. The upper row shows the number.
    fn pictures(r: &mut Reader, most: usize) -> Result<Vec<(i64, u32)>, String> {
        let mut out = Vec::new();
        while out.len() < most {
            let Some(p) = r.picture().map_err(|e| e.to_string())? else {
                break;
            };
            let row = &p.data[9 * p.layout.stride..];
            let bit = |n, i: usize| n << 1 | u32::from(row[i * 20 + 10] > 128);
            out.push((p.time, (0..8).fold(0, bit)));
        }
        Ok(out)
    }
}
