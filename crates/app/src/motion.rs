//! 元件動畫：游標移上去和按下時漸變，新出現的元件滑進來。
//! 動畫中才要求重畫，閒置時不耗電。

use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, overlay, renderer};
use iced::animation::{Animation, Easing};
use iced::time::{Duration, Instant};
use iced::{
    Color, Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector, mouse, window,
};

const HOVER: Duration = Duration::from_millis(140);
const ENTER: Duration = Duration::from_millis(220);
/// 方塊按鈕按下時下沉的距離
const DEPTH: f32 = 2.0;
/// 新元件從下方幾個像素滑進來
const SLIDE: f32 = 12.0;

pub trait Motion<'a, Message>: Into<Element<'a, Message>> + Sized {
    /// 可以點的元件：游標移上去和按下時漸變
    fn smooth(self) -> Element<'a, Message>
    where
        Message: 'a,
    {
        Element::new(Hover(self.into(), false))
    }

    /// 方塊按鈕：上亮下暗的邊，游標移上去是白框，按下時整塊沉下去
    fn block(self) -> Element<'a, Message>
    where
        Message: 'a,
    {
        Element::new(Hover(self.into(), true))
    }

    /// 格子的外框，`solid` 是啟用中的實線，否則是虛線
    fn outline(self, solid: bool) -> Element<'a, Message>
    where
        Message: 'a,
    {
        Element::new(Outline(self.into(), solid))
    }

    /// 新出現時滑進來並亮一下
    fn appear(self) -> Element<'a, Message>
    where
        Message: 'a,
    {
        Element::new(Appear(self.into()))
    }
}

impl<'a, Message, T: Into<Element<'a, Message>>> Motion<'a, Message> for T {}

struct Fade {
    on: Animation<bool>,
    now: Instant,
}

impl Fade {
    fn new(duration: Duration) -> Self {
        Self {
            on: Animation::new(false)
                .duration(duration)
                .easing(Easing::EaseOut),
            now: Instant::now(),
        }
    }

    /// 記下目前時間和目標，還沒到目標就繼續要求重畫
    fn drive<Message>(&mut self, target: bool, event: &Event, shell: &mut Shell<'_, Message>) {
        if let Event::Window(window::Event::RedrawRequested(now)) = event {
            self.now = *now;
        }
        if self.on.value() != target {
            self.now = Instant::now();
            self.on.go_mut(target, self.now);
            shell.request_redraw();
        } else if self.on.is_animating(self.now) {
            shell.request_redraw();
        }
    }

    fn level(&self) -> f32 {
        self.on.interpolate(0.0, 1.0, self.now)
    }
}

fn fill(renderer: &mut Renderer, bounds: Rectangle, color: Color) {
    use iced::advanced::Renderer as _;
    if color.a > 0.0 {
        let quad = renderer::Quad {
            bounds,
            ..renderer::Quad::default()
        };
        renderer.fill_quad(quad, color);
    }
}

fn tint(renderer: &mut Renderer, bounds: Rectangle, theme: &Theme, alpha: f32) {
    // 文字色：深色主題變亮，淺色主題變暗
    fill(renderer, bounds, theme.palette().text.scale_alpha(alpha));
}

/// 外框裡面一圈：上緣細亮邊，下緣較厚的暗邊，按下時對調。`hover` 讓外框變白
fn bevel(renderer: &mut Renderer, b: Rectangle, hover: f32, press: f32) {
    let strip = |x, y, width, height| Rectangle {
        x,
        y,
        width,
        height,
    };
    let (w, h) = (b.width - 4.0, b.height - 4.0);
    let light = Color::WHITE.scale_alpha(0.18);
    let dark = Color::BLACK.scale_alpha(0.38);
    let (top, bottom) = if press > 0.5 {
        (dark, light)
    } else {
        (light, dark)
    };
    fill(renderer, strip(b.x + 2.0, b.y + 2.0, w, 2.0), top);
    fill(
        renderer,
        strip(b.x + 2.0, b.y + b.height - 6.0, w, 4.0),
        bottom,
    );
    let white = Color::WHITE.scale_alpha(hover);
    fill(renderer, strip(b.x, b.y, b.width, 2.0), white);
    fill(
        renderer,
        strip(b.x, b.y + b.height - 2.0, b.width, 2.0),
        white,
    );
    fill(renderer, strip(b.x, b.y + 2.0, 2.0, h), white);
    fill(
        renderer,
        strip(b.x + b.width - 2.0, b.y + 2.0, 2.0, h),
        white,
    );
}

/// 除了畫面和事件之外，都照原本的元件
macro_rules! forward {
    () => {
        fn children(&self) -> Vec<Tree> {
            vec![Tree::new(&self.0)]
        }

        fn diff(&self, tree: &mut Tree) {
            tree.diff_children(std::slice::from_ref(&self.0));
        }

        fn size(&self) -> Size<Length> {
            self.0.as_widget().size()
        }

        fn size_hint(&self) -> Size<Length> {
            self.0.as_widget().size_hint()
        }

        fn layout(
            &mut self,
            tree: &mut Tree,
            renderer: &Renderer,
            limits: &layout::Limits,
        ) -> layout::Node {
            self.0
                .as_widget_mut()
                .layout(&mut tree.children[0], renderer, limits)
        }

        fn operate(
            &mut self,
            tree: &mut Tree,
            layout: Layout<'_>,
            renderer: &Renderer,
            operation: &mut dyn Operation,
        ) {
            self.0
                .as_widget_mut()
                .operate(&mut tree.children[0], layout, renderer, operation);
        }

        fn mouse_interaction(
            &self,
            tree: &Tree,
            layout: Layout<'_>,
            cursor: mouse::Cursor,
            viewport: &Rectangle,
            renderer: &Renderer,
        ) -> mouse::Interaction {
            self.0.as_widget().mouse_interaction(
                &tree.children[0],
                layout,
                cursor,
                viewport,
                renderer,
            )
        }

        fn overlay<'b>(
            &'b mut self,
            tree: &'b mut Tree,
            layout: Layout<'b>,
            renderer: &Renderer,
            viewport: &Rectangle,
            translation: Vector,
        ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
            self.0.as_widget_mut().overlay(
                &mut tree.children[0],
                layout,
                renderer,
                viewport,
                translation,
            )
        }
    };
}

/// 第二欄是不是方塊按鈕
struct Hover<'a, Message>(Element<'a, Message>, bool);

struct HoverState {
    hover: Fade,
    /// 按下時立刻到底，放開後彈回來
    press: Fade,
    held: bool,
}

impl<Message> Widget<Message, Theme, Renderer> for Hover<'_, Message> {
    forward!();

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<HoverState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(HoverState {
            hover: Fade::new(HOVER),
            press: Fade::new(HOVER),
            held: false,
        })
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.0.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        // 停用的按鈕不回報指標或抓取游標，所以不會變亮
        let interaction = self.mouse_interaction(tree, layout, cursor, viewport, renderer);
        let over = cursor.is_over(layout.bounds())
            && matches!(
                interaction,
                mouse::Interaction::Pointer
                    | mouse::Interaction::Grab
                    | mouse::Interaction::Grabbing
            );
        let state = tree.state.downcast_mut::<HoverState>();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) if over => {
                state.held = true;
                state.press.on = Animation::new(true).duration(HOVER).easing(Easing::EaseOut);
                shell.request_redraw();
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) if state.held => {
                state.held = false;
                shell.request_redraw();
            }
            _ => {}
        }
        state.hover.drive(over, event, shell);
        state.press.drive(state.held, event, shell);
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        let state = tree.state.downcast_ref::<HoverState>();
        let (hover, press) = (state.hover.level(), state.press.level());
        let bounds = layout.bounds();
        let block = self.1;
        // 位移取整數像素，字不會糊
        let sink = if block { (DEPTH * press).round() } else { 0.0 };
        renderer.with_translation(Vector::new(0.0, sink), |renderer| {
            self.0.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                layout,
                cursor,
                viewport,
            );
            // 同一層裡色塊畫在文字下面，字不會被蓋淡
            tint(renderer, bounds, theme, 0.12 * hover.max(press));
            if block {
                bevel(renderer, bounds, hover, press);
            }
        });
    }
}

/// 第二欄是不是實線
struct Outline<'a, Message>(Element<'a, Message>, bool);

impl<Message> Widget<Message, Theme, Renderer> for Outline<'_, Message> {
    forward!();

    fn tag(&self) -> tree::Tag {
        tree::Tag::stateless()
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.0.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.0.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
        let b = layout.bounds();
        let (color, dash, gap) = if self.1 {
            (theme.palette().primary, f32::MAX, 0.0)
        } else {
            (theme.palette().text.scale_alpha(0.45), 8.0, 6.0)
        };
        // 四邊各自從起點排虛線，超出的部分截掉
        let mut x = 0.0;
        while x < b.width {
            let width = dash.min(b.width - x);
            for y in [b.y, b.y + b.height - 2.0] {
                let edge = Rectangle {
                    x: b.x + x,
                    y,
                    width,
                    height: 2.0,
                };
                fill(renderer, edge, color);
            }
            x += width + gap;
        }
        let mut y = 0.0;
        while y < b.height {
            let height = dash.min(b.height - y);
            for x in [b.x, b.x + b.width - 2.0] {
                let edge = Rectangle {
                    x,
                    y: b.y + y,
                    width: 2.0,
                    height,
                };
                fill(renderer, edge, color);
            }
            y += height + gap;
        }
    }
}

struct Appear<'a, Message>(Element<'a, Message>);

struct AppearState(Fade);

impl<Message> Widget<Message, Theme, Renderer> for Appear<'_, Message> {
    forward!();

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<AppearState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(AppearState(Fade::new(ENTER)))
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        tree.state
            .downcast_mut::<AppearState>()
            .0
            .drive(true, event, shell);
        self.0.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        let rest = 1.0 - tree.state.downcast_ref::<AppearState>().0.level();
        // 位移取整數像素，字不會糊
        let offset = Vector::new(0.0, (SLIDE * rest).round());
        renderer.with_translation(offset, |renderer| {
            self.0.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                layout,
                cursor,
                viewport,
            );
            tint(renderer, layout.bounds(), theme, 0.18 * rest);
        });
    }
}
