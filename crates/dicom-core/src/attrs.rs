//! Attribute access that separates "absent" from "present but unreadable".

use dicom_core::Tag;
use dicom_object::InMemDicomObject;

use crate::error::{DicomError, Result};

pub(crate) type Obj = InMemDicomObject;

/// A tag with the keyword used in error messages.
#[derive(Clone, Copy)]
pub(crate) struct Attr(pub Tag, pub &'static str);

macro_rules! attrs {
    ($($name:ident = ($g:literal, $e:literal) $kw:literal;)*) => {
        $(pub(crate) const $name: Attr = Attr(Tag($g, $e), $kw);)*
    };
}

attrs! {
    ROWS = (0x0028, 0x0010) "Rows";
    COLUMNS = (0x0028, 0x0011) "Columns";
    SAMPLES_PER_PIXEL = (0x0028, 0x0002) "SamplesPerPixel";
    PHOTOMETRIC = (0x0028, 0x0004) "PhotometricInterpretation";
    PLANAR_CONFIGURATION = (0x0028, 0x0006) "PlanarConfiguration";
    NUMBER_OF_FRAMES = (0x0028, 0x0008) "NumberOfFrames";
    BITS_ALLOCATED = (0x0028, 0x0100) "BitsAllocated";
    BITS_STORED = (0x0028, 0x0101) "BitsStored";
    HIGH_BIT = (0x0028, 0x0102) "HighBit";
    PIXEL_REPRESENTATION = (0x0028, 0x0103) "PixelRepresentation";
    PIXEL_SPACING = (0x0028, 0x0030) "PixelSpacing";
    IMAGER_PIXEL_SPACING = (0x0018, 0x1164) "ImagerPixelSpacing";
    MAGNIFICATION = (0x0018, 0x1114) "EstimatedRadiographicMagnificationFactor";
    PIXEL_SPACING_CALIBRATION = (0x0028, 0x0A02) "PixelSpacingCalibrationType";
    SLICE_THICKNESS = (0x0018, 0x0050) "SliceThickness";
    IMAGE_POSITION = (0x0020, 0x0032) "ImagePositionPatient";
    IMAGE_ORIENTATION = (0x0020, 0x0037) "ImageOrientationPatient";
    RESCALE_INTERCEPT = (0x0028, 0x1052) "RescaleIntercept";
    RESCALE_SLOPE = (0x0028, 0x1053) "RescaleSlope";
    RESCALE_TYPE = (0x0028, 0x1054) "RescaleType";
    MODALITY_LUT = (0x0028, 0x3000) "ModalityLUTSequence";
    VOI_LUT = (0x0028, 0x3010) "VOILUTSequence";
    WINDOW_CENTER = (0x0028, 0x1050) "WindowCenter";
    WINDOW_WIDTH = (0x0028, 0x1051) "WindowWidth";
    VOI_LUT_FUNCTION = (0x0028, 0x1056) "VOILUTFunction";
    SHARED_GROUPS = (0x5200, 0x9229) "SharedFunctionalGroupsSequence";
    PER_FRAME_GROUPS = (0x5200, 0x9230) "PerFrameFunctionalGroupsSequence";
    PLANE_POSITION = (0x0020, 0x9113) "PlanePositionSequence";
    PLANE_ORIENTATION = (0x0020, 0x9116) "PlaneOrientationSequence";
    PIXEL_MEASURES = (0x0028, 0x9110) "PixelMeasuresSequence";
    PIXEL_VALUE_TRANSFORMATION = (0x0028, 0x9145) "PixelValueTransformationSequence";
    FRAME_VOI_LUT = (0x0028, 0x9132) "FrameVOILUTSequence";
    EXTENDED_OFFSET_TABLE = (0x7FE0, 0x0001) "ExtendedOffsetTable";
    TOTAL_LENGTH = (0x7FE0, 0x0003) "EncapsulatedPixelDataValueTotalLength";
    SOP_CLASS_UID = (0x0008, 0x0016) "SOPClassUID";
    SOP_INSTANCE_UID = (0x0008, 0x0018) "SOPInstanceUID";
    STUDY_INSTANCE_UID = (0x0020, 0x000D) "StudyInstanceUID";
    SERIES_INSTANCE_UID = (0x0020, 0x000E) "SeriesInstanceUID";
    FRAME_OF_REFERENCE_UID = (0x0020, 0x0052) "FrameOfReferenceUID";
    MODALITY = (0x0008, 0x0060) "Modality";
    PATIENT_NAME = (0x0010, 0x0010) "PatientName";
    PATIENT_ID = (0x0010, 0x0020) "PatientID";
    PATIENT_BIRTH_DATE = (0x0010, 0x0030) "PatientBirthDate";
    PATIENT_SEX = (0x0010, 0x0040) "PatientSex";
    PATIENT_WEIGHT = (0x0010, 0x1030) "PatientWeight";
    STUDY_DATE = (0x0008, 0x0020) "StudyDate";
    STUDY_TIME = (0x0008, 0x0030) "StudyTime";
    STUDY_DESCRIPTION = (0x0008, 0x1030) "StudyDescription";
    SERIES_DESCRIPTION = (0x0008, 0x103E) "SeriesDescription";
    LOSSY = (0x0028, 0x2110) "LossyImageCompression";
    LATERALITY = (0x0020, 0x0060) "Laterality";
    IMAGE_LATERALITY = (0x0020, 0x0062) "ImageLaterality";
    VIEW_POSITION = (0x0018, 0x5101) "ViewPosition";
    VIEW_CODES = (0x0054, 0x0220) "ViewCodeSequence";
    CODE_VALUE = (0x0008, 0x0100) "CodeValue";
    CODE_MEANING = (0x0008, 0x0104) "CodeMeaning";
    LOSSY_RATIO = (0x0028, 0x2112) "LossyImageCompressionRatio";
    ACCESSION_NUMBER = (0x0008, 0x0050) "AccessionNumber";
    SERIES_NUMBER = (0x0020, 0x0011) "SeriesNumber";
    INSTANCE_NUMBER = (0x0020, 0x0013) "InstanceNumber";
    SERIES_DATE = (0x0008, 0x0021) "SeriesDate";
    SERIES_TIME = (0x0008, 0x0031) "SeriesTime";
    ACQUISITION_DATE = (0x0008, 0x0022) "AcquisitionDate";
    ACQUISITION_TIME = (0x0008, 0x0032) "AcquisitionTime";
    ACQUISITION_DATE_TIME = (0x0008, 0x002A) "AcquisitionDateTime";
    TIMEZONE_OFFSET = (0x0008, 0x0201) "TimezoneOffsetFromUTC";
    UNITS = (0x0054, 0x1001) "Units";
    SUV_TYPE = (0x0054, 0x1006) "SUVType";
    DECAY_CORRECTION = (0x0054, 0x1102) "DecayCorrection";
    RADIOPHARMACEUTICAL = (0x0054, 0x0016) "RadiopharmaceuticalInformationSequence";
    RADIOPHARMACEUTICAL_START_TIME = (0x0018, 0x1072) "RadiopharmaceuticalStartTime";
    RADIOPHARMACEUTICAL_START_DATE_TIME = (0x0018, 0x1078) "RadiopharmaceuticalStartDateTime";
    RADIONUCLIDE_TOTAL_DOSE = (0x0018, 0x1074) "RadionuclideTotalDose";
    RADIONUCLIDE_HALF_LIFE = (0x0018, 0x1075) "RadionuclideHalfLife";
}

impl Attr {
    pub fn missing(self) -> DicomError {
        DicomError::Missing {
            tag: self.0,
            name: self.1,
        }
    }

    pub fn invalid(self, value: impl ToString) -> DicomError {
        DicomError::Invalid {
            tag: self.0,
            name: self.1,
            value: value.to_string(),
        }
    }
}

/// Text value without padding, or `None` when absent or empty.
pub(crate) fn text(obj: &Obj, a: Attr) -> Option<String> {
    let value = obj.get(a.0)?.to_str().ok()?;
    let value = value.trim_matches(['\0', ' ']);
    (!value.is_empty()).then(|| value.to_owned())
}

/// All values as numbers. Absent and empty give `None`; anything that is not
/// a finite number is an error.
pub(crate) fn numbers(obj: &Obj, a: Attr) -> Result<Option<Vec<f64>>> {
    let Some(element) = obj.get(a.0) else {
        return Ok(None);
    };
    let blank = element
        .to_str()
        .is_ok_and(|s| s.trim_matches(['\0', ' ']).is_empty());
    if blank {
        return Ok(None);
    }
    let values = element.to_multi_float64().map_err(|e| a.invalid(e))?;
    if values.iter().any(|v| !v.is_finite()) {
        return Err(a.invalid("not a finite number"));
    }
    Ok((!values.is_empty()).then_some(values))
}

pub(crate) fn number(obj: &Obj, a: Attr) -> Result<Option<f64>> {
    Ok(numbers(obj, a)?.and_then(|v| v.first().copied()))
}

/// First value as an unsigned integer.
pub(crate) fn uint(obj: &Obj, a: Attr) -> Result<Option<u32>> {
    let Some(v) = number(obj, a)? else {
        return Ok(None);
    };
    if v.fract() != 0.0 || !(0.0..=f64::from(u32::MAX)).contains(&v) {
        return Err(a.invalid(v));
    }
    Ok(Some(v as u32))
}

pub(crate) fn need_uint(obj: &Obj, a: Attr) -> Result<u32> {
    uint(obj, a)?.ok_or_else(|| a.missing())
}

pub(crate) fn items(obj: &Obj, a: Attr) -> &[Obj] {
    obj.get(a.0).and_then(|e| e.items()).unwrap_or(&[])
}
