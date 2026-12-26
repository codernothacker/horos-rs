use std::borrow::Cow;

/// A coded concept (PS3.16).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Code {
    pub value: Cow<'static, str>,
    pub scheme: Cow<'static, str>,
    pub meaning: Cow<'static, str>,
}

impl Code {
    pub const fn new(value: &'static str, scheme: &'static str, meaning: &'static str) -> Self {
        Code {
            value: Cow::Borrowed(value),
            scheme: Cow::Borrowed(scheme),
            meaning: Cow::Borrowed(meaning),
        }
    }

    /// Same concept, whatever the meaning says.
    pub fn is(&self, other: &Code) -> bool {
        self.value == other.value && self.scheme == other.scheme
    }
}

macro_rules! codes {
    ($($name:ident = $value:literal $scheme:literal $meaning:literal;)*) => {
        $(pub(crate) const $name: Code = Code::new($value, $scheme, $meaning);)*

        /// Whether a text is a part of one of these.
        pub(crate) fn is_known(text: &str) -> bool {
            [$($value, $scheme, $meaning),*].contains(&text)
        }

        // Longer ones do not fit into SH and LO.
        $(const _: () = assert!($value.len() <= 16 && $meaning.len() <= 64);)*
    };
}

codes! {
    REPORT = "126000" "DCM" "Imaging Measurement Report";
    LANGUAGE = "121049" "DCM" "Language of Content Item and Descendants";
    ENGLISH = "en" "RFC5646" "English";
    OBSERVER_TYPE = "121005" "DCM" "Observer Type";
    DEVICE = "121007" "DCM" "Device";
    DEVICE_UID = "121012" "DCM" "Device Observer UID";
    DEVICE_NAME = "121013" "DCM" "Device Observer Name";
    DEVICE_MANUFACTURER = "121014" "DCM" "Device Observer Manufacturer";
    DEVICE_MODEL = "121015" "DCM" "Device Observer Model Name";
    PROCEDURE_REPORTED = "121058" "DCM" "Procedure reported";
    IMAGING_PROCEDURE = "363679005" "SCT" "Imaging procedure";
    IMAGING_MEASUREMENTS = "126010" "DCM" "Imaging Measurements";
    GROUP = "125007" "DCM" "Measurement Group";
    TRACKING_ID = "112039" "DCM" "Tracking Identifier";
    TRACKING_UID = "112040" "DCM" "Tracking Unique Identifier";
    FINDING = "121071" "DCM" "Finding";
    COMMENT = "121106" "DCM" "Comment";
    IMAGE_REGION = "111030" "DCM" "Image Region";
    REFERENCED_SEGMENT = "121191" "DCM" "Referenced Segment";
    REFERENCED_SEG_FRAME = "121214" "DCM" "Referenced Segmentation Frame";
    SOURCE_FOR_SEGMENTATION = "121233" "DCM" "Source image for segmentation";
    SOURCE_IMAGE = "121322" "DCM" "Source image for image processing operation";
    SEGMENTATION = "113076" "DCM" "Segmentation";
    SOURCE_OF_MEASUREMENT = "121112" "DCM" "Source of Measurement";
    ARM = "121223" "DCM" "Arm of angle";
    VECTOR = "121225" "DCM" "Vector";
    METHOD = "370129005" "SCT" "Measurement Method";
    DERIVATION = "121401" "DCM" "Derivation";

    LENGTH = "410668003" "SCT" "Length";
    PATH_LENGTH = "121211" "DCM" "Path length";
    DISTANCE = "121206" "DCM" "Distance";
    AXIS_1 = "AXIS_1" "99VROISTORE" "Length of axis 1";
    AXIS_2 = "AXIS_2" "99VROISTORE" "Length of axis 2";
    LINE_A = "LINE_A" "99VROISTORE" "Length of line A";
    LINE_B = "LINE_B" "99VROISTORE" "Length of line B, perpendicular to A";
    LINE_C = "LINE_C" "99VROISTORE" "Length of line C, perpendicular to A";
    ANGLE = "1483009" "SCT" "Angle";
    COBB_ANGLE = "285285000" "SCT" "Cobb angle";
    AREA = "42798000" "SCT" "Area";
    PERIMETER = "131191004" "SCT" "Perimeter";
    PIXEL_COUNT = "130922" "DCM" "Number of pixels";
    ATTENUATION = "112031" "DCM" "Attenuation Coefficient";
    SUV_BW = "126401" "DCM" "SUVbw";
    MEAN = "373098007" "SCT" "Mean";
    SD = "386136009" "SCT" "Standard Deviation";
    MINIMUM = "255605001" "SCT" "Minimum";
    MAXIMUM = "56851009" "SCT" "Maximum";
    MEDIAN = "373099004" "SCT" "Median";
    TOTAL = "255619001" "SCT" "Total";

    NOT_A_NUMBER = "114000" "DCM" "Not a number";
    POLYGON_AREA = "122501" "DCM" "Area of closed irregular polygon";
    ELLIPSE_AREA = "ELLIPSE_AREA" "99VROISTORE" "Area of ellipse from its axes";
    PIXEL_AREA = "PIXEL_AREA" "99VROISTORE" "Number of pixels times pixel area";
    AT_DETECTOR = "AT_DETECTOR" "99VROISTORE" "Not corrected for radiographic magnification";
    BY_HAND = "BY_HAND" "99VROISTORE" "Pixel size calibrated by hand";
    BY_HAND_AT_DETECTOR = "BY_HAND_DETECTOR" "99VROISTORE" "Calibrated by hand, size at the detector, not in the patient";
    CHANGED_PIXELS = "CHANGED_PIXELS" "99VROISTORE" "Pixels inside the outline, after values were changed by hand";
    PIXEL_CENTRES = "PIXEL_CENTRES" "99VROISTORE" "Pixels whose centre is inside the outline";

    MM = "mm" "UCUM" "mm";
    MM2 = "mm2" "UCUM" "mm2";
    PIXELS = "{pixels}" "UCUM" "pixels";
    DEGREE = "deg" "UCUM" "deg";
    NO_UNITS = "1" "UCUM" "no units";
    HOUNSFIELD = "[hnsf'U]" "UCUM" "Hounsfield unit";
    G_PER_ML = "g/ml{SUVbw}" "UCUM" "Standardized Uptake Value body weight";
    BQ_PER_ML = "Bq/ml" "UCUM" "Bq/ml";

    SPATIAL_CONCEPT = "309825002" "SCT" "Spatial and Relational Concept";
}
