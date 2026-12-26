//! 控件表面使用已录制的画布。整个主题共享指令，不携带插件回调。
use super::Theme;
use crate::view::{Canvas, Color};
use std::sync::LazyLock;

#[derive(Clone, Debug)]
pub enum Surface {
    Color(Color),
    Canvas(Canvas),
}

#[derive(Clone, Debug, Default)]
pub struct States {
    pub background: Option<Surface>,
    pub hover: Option<Surface>,
    pub pressed: Option<Surface>,
}

#[derive(Clone, Debug, Default)]
pub struct ButtonStyle {
    pub height: Option<f32>,
    pub radius: Option<f32>,
    pub normal: ButtonAppearance,
    /// 主题快照已补齐继承项；整框只换外观，不另设布局度量。
    pub bounds: Option<Box<ButtonAppearance>>,
}

impl ButtonStyle {
    pub fn appearance(&self, bounds: bool) -> &ButtonAppearance {
        if bounds && let Some(style) = &self.bounds {
            return style;
        }
        &self.normal
    }
}

#[derive(Clone, Debug, Default)]
pub struct ButtonAppearance {
    pub states: States,
    pub selected: Option<Surface>,
    pub disabled: Option<Surface>,
    pub loading: Option<Surface>,
    pub foreground: Option<Color>,
    pub selected_foreground: Option<Color>,
    pub disabled_foreground: Option<Color>,
    pub border: Option<Color>,
    pub border_width: Option<f32>,
    /// 仅整框按钮使用。缺省补明暗双线，显式透明关闭额外边线。
    pub edge: Option<Color>,
}

#[derive(Clone, Debug, Default)]
pub struct SegmentedStyle {
    pub states: States,
    pub height: Option<f32>,
    pub radius: Option<f32>,
    pub label_padding: Option<f32>,
    pub fill: Option<Surface>,
    pub disabled: Option<Surface>,
    pub foreground: Option<Color>,
    pub selected_foreground: Option<Color>,
    pub disabled_foreground: Option<Color>,
}

#[derive(Clone, Debug, Default)]
pub struct TrackStyle {
    pub states: States,
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub radius: Option<f32>,
    pub fill: Option<Surface>,
    pub thumb: Option<Surface>,
    pub thumb_size: Option<f32>,
    pub thumb_radius: Option<f32>,
}

#[derive(Clone, Debug, Default)]
pub struct ProgressStyle {
    pub height: Option<f32>,
    pub radius: Option<f32>,
    pub gap: Option<f32>,
    pub background: Option<Surface>,
    pub buffer: Option<Surface>,
    pub fill: Option<Surface>,
}

#[derive(Clone, Debug, Default)]
pub struct RingStyle {
    pub size: Option<f32>,
    pub stroke_width: Option<f32>,
    pub round: Option<bool>,
    pub background: Option<Surface>,
    pub fill: Option<Surface>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MenuStyle {
    pub background: Option<Color>,
    pub foreground: Option<Color>,
    pub hover: Option<Color>,
    pub pressed: Option<Color>,
    pub border: Option<Color>,
    pub border_width: Option<f32>,
    pub radius: Option<f32>,
    pub padding: Option<f32>,
    pub row_height: Option<f32>,
    pub width: Option<f32>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FocusStyle {
    pub color: Option<Color>,
    pub width: Option<f32>,
    pub offset: Option<f32>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct EditorStyle {
    pub background: Option<Color>,
    pub foreground: Option<Color>,
    pub placeholder: Option<Color>,
}

#[derive(Clone, Debug, Default)]
pub struct Controls {
    pub button: ButtonStyle,
    pub segmented: SegmentedStyle,
    pub toggle: TrackStyle,
    pub progress: ProgressStyle,
    pub slider: TrackStyle,
    pub ring: RingStyle,
    pub gauge: RingStyle,
    pub spinner: RingStyle,
    pub menu: MenuStyle,
    pub focus: FocusStyle,
    pub editor: EditorStyle,
}

impl Controls {
    pub fn get(theme: Option<&Theme>) -> &Self {
        static DEFAULT: LazyLock<Controls> = LazyLock::new(Controls::default);
        match theme {
            Some(t) => &t.controls,
            None => &DEFAULT,
        }
    }

    pub fn dial(&self, gauge: bool) -> &RingStyle {
        if gauge { &self.gauge } else { &self.ring }
    }
}

#[test]
fn layout_and_hits_share_control_metrics() {
    use crate::{
        TextMeasurer,
        activity::{ActivityViews, ExpandedSize, ExpandedViews},
        geometry::Point,
        layout::{self, Monospace, Paint},
        view::{SegmentedOption, Size, TextStyle, View, ViewKind},
    };
    use std::sync::Arc;

    struct Styled(Arc<Theme>);
    impl TextMeasurer for Styled {
        fn theme(&self) -> Option<Arc<Theme>> {
            Some(self.0.clone())
        }
        fn measure(&self, text: &str, style: TextStyle, width: f32, lines: u8) -> Size {
            Monospace.measure(text, style, width, lines)
        }
    }

    let mut controls = Controls::default();
    controls.button.height = Some(30.);
    controls.button.radius = Some(0.);
    controls.segmented.height = Some(26.);
    controls.segmented.radius = Some(7.);
    controls.toggle.width = Some(18.);
    controls.toggle.height = Some(20.);
    controls.toggle.radius = Some(4.);
    controls.ring.size = Some(36.);
    controls.ring.stroke_width = Some(8.);
    controls.slider.height = Some(8.);
    controls.slider.radius = Some(1.);
    controls.progress.height = Some(3.);
    let text = Styled(Arc::new(Theme {
        controls: controls.into(),
        button_height: Some(40.),
        ..Default::default()
    }));
    let mut ring = View::ring(0.5, None);
    if let ViewKind::Ring(r) = &mut ring.kind {
        r.center = Some(Box::new(View::symbol_with("Bell", Some(30.), None)));
    }
    let segmented = View::new(ViewKind::Segmented {
        value: "a".into(),
        options: ["a", "b"]
            .map(|s| SegmentedOption {
                key: s.into(),
                label: s.into(),
                disabled: false,
            })
            .into(),
        color: None,
        generation: 1,
    })
    .key("group");
    let views = ActivityViews {
        expanded: ExpandedViews {
            leading: Some(ring),
            center: Some(View::hstack(
                4.,
                vec![View::button(View::symbol("Play")), segmented],
            )),
            trailing: Some(View::toggle(false, None)),
            bottom: Some(View::vstack(
                12.,
                vec![View::slider(0.5, None), View::progress(0.5, None)],
            )),
            ..Default::default()
        },
        ..Default::default()
    };
    let layout = layout::expanded(&views, ExpandedSize::L, 1024., &text);
    let [ring, icon, button, _, group, first, _, toggle, slider, bar] =
        layout.primitives.as_slice()
    else {
        panic!("应生成每一类控件及其子树");
    };
    assert_eq!((ring.rect.width, icon.rect.width), (36., 20.));
    assert_eq!((button.rect.height, button.radius), (30., 0.));
    assert_eq!((group.rect.height, first.radius), (26., 7.));
    assert_eq!(first.rect, layout::segmented_cell(group.rect, 2, 0., 1.));
    assert_eq!((toggle.rect.width, toggle.rect.height), (18., 20.));
    for (p, hit) in [(button, true), (toggle, false), (first, false)] {
        let corner = Point::new(p.rect.x + 0.1, p.rect.y + 0.1);
        assert_eq!(p.paint.control_contains(p.rect, p.radius, corner), hit);
    }
    assert!(matches!(slider.paint, Paint::Slider(_)));
    assert_eq!((slider.rect.height, bar.rect.height), (8., 3.));
    let (hit, _) = slider.paint.control_bounds(slider.rect, slider.radius);
    assert_eq!((slider.radius, hit.height), (1., 20.));
}
