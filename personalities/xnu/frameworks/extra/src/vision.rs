//! Thin shim for `Vision.framework` (20 Chrome x86_64 imports).

use crate::{cfstr_export, define_objc_class};
use poly_mac_extra::constants::*;

cfstr_export!(VNBarcodeSymbologyAztec, DATA_VN_AZTEC, VN_BARCODE_SYMBOLOGY_AZTEC_Z);
cfstr_export!(VNBarcodeSymbologyCode128, DATA_VN_CODE128, VN_BARCODE_SYMBOLOGY_CODE128_Z);
cfstr_export!(VNBarcodeSymbologyCode39, DATA_VN_CODE39, VN_BARCODE_SYMBOLOGY_CODE39_Z);
cfstr_export!(
    VNBarcodeSymbologyCode39Checksum,
    DATA_VN_CODE39_CS,
    VN_BARCODE_SYMBOLOGY_CODE39_CHECKSUM_Z
);
cfstr_export!(
    VNBarcodeSymbologyCode39FullASCII,
    DATA_VN_CODE39_FA,
    VN_BARCODE_SYMBOLOGY_CODE39_FULL_ASCII_Z
);
cfstr_export!(
    VNBarcodeSymbologyCode39FullASCIIChecksum,
    DATA_VN_CODE39_FACS,
    VN_BARCODE_SYMBOLOGY_CODE39_FULL_ASCII_CHECKSUM_Z
);
cfstr_export!(VNBarcodeSymbologyCode93, DATA_VN_CODE93, VN_BARCODE_SYMBOLOGY_CODE93_Z);
cfstr_export!(VNBarcodeSymbologyCode93i, DATA_VN_CODE93I, VN_BARCODE_SYMBOLOGY_CODE93I_Z);
cfstr_export!(VNBarcodeSymbologyDataMatrix, DATA_VN_DM, VN_BARCODE_SYMBOLOGY_DATA_MATRIX_Z);
cfstr_export!(VNBarcodeSymbologyEAN13, DATA_VN_EAN13, VN_BARCODE_SYMBOLOGY_EAN13_Z);
cfstr_export!(VNBarcodeSymbologyEAN8, DATA_VN_EAN8, VN_BARCODE_SYMBOLOGY_EAN8_Z);
cfstr_export!(VNBarcodeSymbologyI2of5, DATA_VN_I2OF5, VN_BARCODE_SYMBOLOGY_I2OF5_Z);
cfstr_export!(
    VNBarcodeSymbologyI2of5Checksum,
    DATA_VN_I2OF5_CS,
    VN_BARCODE_SYMBOLOGY_I2OF5_CHECKSUM_Z
);
cfstr_export!(VNBarcodeSymbologyITF14, DATA_VN_ITF14, VN_BARCODE_SYMBOLOGY_ITF14_Z);
cfstr_export!(VNBarcodeSymbologyPDF417, DATA_VN_PDF417, VN_BARCODE_SYMBOLOGY_PDF417_Z);
cfstr_export!(VNBarcodeSymbologyQR, DATA_VN_QR, VN_BARCODE_SYMBOLOGY_QR_Z);
cfstr_export!(VNBarcodeSymbologyUPCE, DATA_VN_UPCE, VN_BARCODE_SYMBOLOGY_UPCE_Z);

define_objc_class!(
    "VNDetectBarcodesRequest",
    OBJC_CLASS_VNDETECTBARCODESREQUEST,
    META_VNDETECTBARCODESREQUEST,
    RO_VNDETECTBARCODESREQUEST,
    MRO_VNDETECTBARCODESREQUEST,
    core::ptr::null(),
    core::ptr::null()
);
define_objc_class!(
    "VNDetectFaceLandmarksRequest",
    OBJC_CLASS_VNDETECTFACELANDMARKSREQUEST,
    META_VNDETECTFACELANDMARKSREQUEST,
    RO_VNDETECTFACELANDMARKSREQUEST,
    MRO_VNDETECTFACELANDMARKSREQUEST,
    core::ptr::null(),
    core::ptr::null()
);
define_objc_class!(
    "VNImageRequestHandler",
    OBJC_CLASS_VNIMAGEREQUESTHANDLER,
    META_VNIMAGEREQUESTHANDLER,
    RO_VNIMAGEREQUESTHANDLER,
    MRO_VNIMAGEREQUESTHANDLER,
    core::ptr::null(),
    core::ptr::null()
);
