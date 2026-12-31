use super::*;

pub fn test_decoder(target: &Target) -> impl FnMut(EncodedVideo) -> Option<Frame> {
    let mut stream = Stream::default();
    let mut picture = Picture::default();
    move |packet| {
        stream
            .decode(packet, &mut picture, target)
            .unwrap()
            .then(|| std::mem::take(&mut picture.data))
    }
}
