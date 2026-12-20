//! Thin shim for `MediaPlayer.framework` (11 Chrome x86_64 imports).

use crate::{cfstr_export, define_objc_class};
use poly_mac_extra::constants::*;

cfstr_export!(MPMediaItemPropertyAlbumTitle, DATA_MP_ALBUM, MP_MEDIA_ITEM_PROP_ALBUM_TITLE_Z);
cfstr_export!(MPMediaItemPropertyArtist, DATA_MP_ARTIST, MP_MEDIA_ITEM_PROP_ARTIST_Z);
cfstr_export!(MPMediaItemPropertyArtwork, DATA_MP_ARTWORK, MP_MEDIA_ITEM_PROP_ARTWORK_Z);
cfstr_export!(
    MPMediaItemPropertyPlaybackDuration,
    DATA_MP_DURATION,
    MP_MEDIA_ITEM_PROP_PLAYBACK_DURATION_Z
);
cfstr_export!(MPMediaItemPropertyTitle, DATA_MP_TITLE, MP_MEDIA_ITEM_PROP_TITLE_Z);
cfstr_export!(
    MPNowPlayingInfoPropertyCurrentPlaybackDate,
    DATA_MP_PLAYBACK_DATE,
    MP_NOW_PLAYING_PROP_CURRENT_PLAYBACK_DATE_Z
);
cfstr_export!(
    MPNowPlayingInfoPropertyElapsedPlaybackTime,
    DATA_MP_ELAPSED,
    MP_NOW_PLAYING_PROP_ELAPSED_PLAYBACK_TIME_Z
);
cfstr_export!(
    MPNowPlayingInfoPropertyPlaybackRate,
    DATA_MP_RATE,
    MP_NOW_PLAYING_PROP_PLAYBACK_RATE_Z
);

define_objc_class!(
    "MPMediaItemArtwork",
    OBJC_CLASS_MPMEDIAITEMARTWORK,
    META_MPMEDIAITEMARTWORK,
    RO_MPMEDIAITEMARTWORK,
    MRO_MPMEDIAITEMARTWORK,
    core::ptr::null(),
    core::ptr::null()
);
define_objc_class!(
    "MPNowPlayingInfoCenter",
    OBJC_CLASS_MPNOWPLAYINGINFOCENTER,
    META_MPNOWPLAYINGINFOCENTER,
    RO_MPNOWPLAYINGINFOCENTER,
    MRO_MPNOWPLAYINGINFOCENTER,
    core::ptr::null(),
    core::ptr::null()
);
define_objc_class!(
    "MPRemoteCommandCenter",
    OBJC_CLASS_MPREMOTECOMMANDCENTER,
    META_MPREMOTECOMMANDCENTER,
    RO_MPREMOTECOMMANDCENTER,
    MRO_MPREMOTECOMMANDCENTER,
    core::ptr::null(),
    core::ptr::null()
);
