"""Makes the report and segmentation of "another program" with highdicom.

    python -I foreign.py FOLDER

All data is made up. The files are committed; run again only to change them.
"""
import sys
from pathlib import Path

import highdicom as hd
import numpy as np
from pydicom.dataset import Dataset, FileMetaDataset
from pydicom.sr.codedict import codes

folder = Path(sys.argv[1])


def ct(z):
    ds = Dataset()
    ds.file_meta = FileMetaDataset()
    ds.file_meta.TransferSyntaxUID = "1.2.840.10008.1.2.1"
    ds.SOPClassUID = "1.2.840.10008.5.1.4.1.1.2"
    ds.SOPInstanceUID = f"2.25.500.{z}"
    ds.StudyInstanceUID, ds.SeriesInstanceUID = "2.25.501", "2.25.502"
    ds.FrameOfReferenceUID = "2.25.503"
    ds.Modality, ds.InstanceNumber, ds.SeriesNumber = "CT", z, 1
    ds.PatientName, ds.PatientID = "Phantom", "P1"
    ds.PatientBirthDate = ds.PatientSex = ds.StudyID = ds.AccessionNumber = ""
    ds.ReferringPhysicianName = ds.PositionReferenceIndicator = ""
    ds.StudyDate, ds.StudyTime = "20200101", "120000"
    ds.Rows, ds.Columns = 20, 16
    ds.ImagePositionPatient, ds.PixelSpacing = [0, 0, z], [1, 1]
    ds.ImageOrientationPatient, ds.SliceThickness = [1, 0, 0, 0, 1, 0], 1
    ds.BitsAllocated = ds.BitsStored = 16
    ds.HighBit, ds.PixelRepresentation, ds.SamplesPerPixel = 15, 0, 1
    ds.PhotometricInterpretation = "MONOCHROME2"
    ds.PixelData = bytes(16 * 20 * 2)
    return ds


images = [ct(1), ct(2)]
mask = np.zeros((2, 20, 16), np.uint8)
mask[0, 3:6, 2:5] = 1
mask[1, 19, 15] = 1
tissue = codes.SCT.Tissue
segment = hd.seg.SegmentDescription(
    segment_number=1, segment_label="spot", segmented_property_category=tissue,
    segmented_property_type=tissue, algorithm_type="MANUAL",
    tracking_uid="2.25.510", tracking_id="spot")
seg = hd.seg.Segmentation(
    source_images=images, pixel_array=mask, segmentation_type="BINARY",
    segment_descriptions=[segment], series_instance_uid="2.25.504", series_number=5,
    sop_instance_uid="2.25.505", instance_number=1, manufacturer="M",
    manufacturer_model_name="N", software_versions="1", device_serial_number="1")
seg.save_as(folder / "foreign_seg.dcm")


def region(kind, points):
    return hd.sr.ImageRegion(kind, np.array(points, float),
                             hd.sr.SourceImageForRegion(images[0].SOPClassUID, images[0].SOPInstanceUID))


def planar(uid, name, **where):
    return hd.sr.PlanarROIMeasurementsAndQualitativeEvaluations(
        tracking_identifier=hd.sr.TrackingIdentifier(uid=uid, identifier=name),
        measurements=[hd.sr.Measurement(name=codes.SCT.Area, value=12.5, unit=codes.UCUM.SquareMillimeter)],
        **where)


groups = [
    planar("2.25.511", "square", referenced_region=region("POLYLINE", [[1, 1], [5, 1], [5, 5], [1, 5], [1, 1]])),
    planar("2.25.512", "round", referenced_region=region("CIRCLE", [[8, 8], [8, 11]])),
    planar("2.25.513", "leaning", referenced_region=region("ELLIPSE", [[4, 4], [10, 10], [8, 6], [6, 8]])),
    planar("2.25.510", "spot", referenced_segment=hd.sr.ReferencedSegmentationFrame(
        # highdicom sorts the frames along the normal: the first one is of the second image.
        seg.SOPClassUID, seg.SOPInstanceUID, 1, 1,
        hd.sr.SourceImageForSegmentation(images[1].SOPClassUID, images[1].SOPInstanceUID))),
    hd.sr.VolumetricROIMeasurementsAndQualitativeEvaluations(
        tracking_identifier=hd.sr.TrackingIdentifier(uid="2.25.514", identifier="whole"),
        referenced_segment=hd.sr.ReferencedSegment(
            seg.SOPClassUID, seg.SOPInstanceUID, 1, source_images=[
                hd.sr.SourceImageForSegmentation(i.SOPClassUID, i.SOPInstanceUID) for i in images])),
]
context = hd.sr.ObservationContext(observer_device_context=hd.sr.ObserverContext(
    codes.DCM.Device, hd.sr.DeviceObserverIdentifyingAttributes(uid="2.25.520")))
report = hd.sr.MeasurementReport(
    observation_context=context, procedure_reported=codes.SCT.ImagingProcedure,
    imaging_measurements=groups)
sr = hd.sr.Comprehensive3DSR(
    evidence=[*images, seg], content=report, series_instance_uid="2.25.506", series_number=6,
    sop_instance_uid="2.25.507", instance_number=1, manufacturer="M")
sr.save_as(folder / "foreign_sr.dcm")
