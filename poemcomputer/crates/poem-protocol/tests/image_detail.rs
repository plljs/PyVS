use poem_protocol::{ContentBlock, ImageDetail};

#[test]
fn image_detail_round_trips_and_legacy_images_keep_their_wire_shape() {
    let mut value = serde_json::json!({
        "type": "image",
        "source": {"type":"base64", "media_type":"image/png", "data":"YWJj"}
    });
    let legacy: ContentBlock = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(&legacy).unwrap(), value);
    value["detail"] = serde_json::json!("high");
    let detailed: ContentBlock = serde_json::from_value(value.clone()).unwrap();
    assert!(matches!(
        detailed,
        ContentBlock::Image {
            detail: Some(ImageDetail::High),
            ..
        }
    ));
    assert_eq!(serde_json::to_value(detailed).unwrap(), value);
    value["detail"] = serde_json::json!("unknown");
    assert!(serde_json::from_value::<ContentBlock>(value).is_err());
}
