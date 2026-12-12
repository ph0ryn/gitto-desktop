use crate::app::{ImagePair, ImageState, State};
use crate::ui::theme::{Palette, small, strong};
use crate::ui::widgets::text_notice;
use rune::{El, col, el, row, text};

/// Images before and after, side by side at the same magnification
/// (`docs/spec.md:59`, `ui.md`: 変更前後を同じ倍率で並べる).
pub(super) fn image_panel(state: &State, p: &Palette, compare: bool) -> El {
    let Some(pair) = state.active_image_pair() else {
        return text_notice(state, p, "The binary content is not available.");
    };
    let (left, right) = if compare {
        (
            Some(("Before", &pair.old, pair.old_image.as_ref())),
            Some(("After", &pair.new, pair.new_image.as_ref())),
        )
    } else if pair.new_image.is_some() || matches!(pair.new, ImageState::Bytes(_)) {
        (None, Some(("After", &pair.new, pair.new_image.as_ref())))
    } else {
        (Some(("Before", &pair.old, pair.old_image.as_ref())), None)
    };
    let scale = image_scale(state, compare, pair);
    let mut row = row()
        .key("image-compare")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .padding(12.0)
        .gap(12.0)
        .center();
    for side in [left, right].into_iter().flatten() {
        row = row.child(image_side(state, p, side.0, side.1, side.2, scale));
    }
    row
}

/// One magnification for both sides, so their pixels stay comparable.
fn image_scale(state: &State, compare: bool, pair: &ImagePair) -> f32 {
    let sizes = [pair.old_image.as_ref(), pair.new_image.as_ref()]
        .into_iter()
        .flatten()
        .filter_map(|image| image.intrinsic_size())
        .collect::<Vec<_>>();
    let max_w = sizes
        .iter()
        .map(|size| size[0])
        .fold(0.0_f32, f32::max)
        .max(1.0);
    let max_h = sizes
        .iter()
        .map(|size| size[1])
        .fold(0.0_f32, f32::max)
        .max(1.0);
    let content = state.viewer_layout().0.content;
    let available = if compare {
        (content - 72.0) / 2.0
    } else {
        content - 48.0
    };
    (available.max(80.0) / max_w).min(420.0 / max_h).min(1.0)
}

fn image_side(
    state: &State,
    p: &Palette,
    label: &str,
    side: &ImageState,
    image: Option<&rune::Image>,
    scale: f32,
) -> El {
    let mut column = col().key(format!("image-side-{label}")).gap(6.0).center();
    column = column.child(text(label).font(strong(state)).color(p.text));
    if let ImageState::Bytes(_) = side {
        if let Some(image) = image {
            if let Some(error) = image.error() {
                column = column.child(
                    text(format!("The image could not be decoded: {}", error.0))
                        .font(small(state))
                        .color(p.deletion)
                        .wrap(),
                );
            } else if let Some(size) = image.intrinsic_size() {
                let [width, height] = size;
                column = column.child(
                    el().key(format!("image-{label}"))
                        .w(width * scale)
                        .h(height * scale)
                        .radius(14.)
                        .border(1., p.border)
                        .pixels(image.pixels()),
                );
            } else {
                column = column.child(
                    el().key(format!("image-{label}"))
                        .w(220.0)
                        .h(160.0)
                        .radius(14.)
                        .border(1., p.border)
                        .pixels_fit(image.pixels(), rune::SurfaceFit::Fit),
                );
            }
        } else {
            column = column.child(
                text("The image is still decoding.")
                    .font(small(state))
                    .color(p.muted),
            );
        }
    } else {
        let reason = crate::app::image_state_label(side)
            .unwrap_or_else(|| "This image is not shown.".to_owned());
        column = column.child(
            col()
                .key(format!("image-note-{label}"))
                .w(220.0)
                .h(120.0)
                .center()
                .padding(8.0)
                .radius(14.)
                .border(1., p.border)
                .fill(p.header)
                .child(text(reason).font(small(state)).color(p.muted).wrap()),
        );
    }
    column
}
