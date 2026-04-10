use galaxy_code_features::Feature;
use galaxy_code_features::Features;
use galaxy_code_protocol::models::ImageDetail;
use galaxy_code_protocol::openai_models::ModelInfo;

pub fn can_request_original_image_detail(features: &Features, model_info: &ModelInfo) -> bool {
    model_info.supports_image_detail_original && features.enabled(Feature::ImageDetailOriginal)
}

pub fn normalize_output_image_detail(
    features: &Features,
    model_info: &ModelInfo,
    detail: Option<ImageDetail>,
) -> Option<ImageDetail> {
    match detail {
        Some(ImageDetail::Original) if can_request_original_image_detail(features, model_info) => {
            Some(ImageDetail::Original)
        }
        Some(ImageDetail::Original) | Some(_) | None => None,
    }
}

#[cfg(test)]
#[path = "image_detail_tests.rs"]
mod tests;
