// SPDX-License-Identifier: MIT OR Apache-2.0
use std::{hint::black_box, time::Instant};
use toren_gui::{Damage, Size, Surface, headless::Headless};

const SIZE: Size = Size {
    width: 800,
    height: 600,
};
const TEXT: &str = "Document preview";
const BACKGROUND: [u8; 4] = [24, 31, 45, 255];
const CARD: [u8; 4] = [45, 61, 87, 255];
const INK: [u8; 4] = [235, 243, 255, 255];
const SAMPLES: usize = 300;

type Rect = (usize, usize, usize, usize);

#[derive(Clone, Copy)]
struct Scene {
    columns: usize,
    rows: usize,
    width: usize,
    height: usize,
    gap_x: usize,
    gap_y: usize,
    y: usize,
}

const LIGHT: Scene = Scene {
    columns: 3,
    rows: 1,
    width: 240,
    height: 220,
    gap_x: 12,
    gap_y: 0,
    y: 100,
};
const PAGE: Scene = Scene {
    columns: 20,
    rows: 10,
    width: 35,
    height: 53,
    gap_x: 3,
    gap_y: 3,
    y: 20,
};

fn rectangles(scene: Scene) -> impl Iterator<Item = Rect> {
    #[cfg(not(feature = "layout"))]
    let row_x = (0..scene.columns).map(move |index| index * (scene.width + scene.gap_x));
    #[cfg(feature = "layout")]
    let row_x = {
        use taffy::prelude::*;
        let mut tree: TaffyTree<()> = TaffyTree::new();
        let cards: Vec<_> = (0..scene.columns)
            .map(|_| {
                tree.new_leaf(Style {
                    size: Size {
                        width: length(scene.width as f32),
                        height: length(scene.height as f32),
                    },
                    ..Style::default()
                })
                .unwrap()
            })
            .collect();
        let row = tree
            .new_with_children(
                Style {
                    gap: Size {
                        width: length(scene.gap_x as f32),
                        height: length(0.0_f32),
                    },
                    ..Style::default()
                },
                &cards,
            )
            .unwrap();
        tree.compute_layout(row, Size::MAX_CONTENT).unwrap();
        cards
            .into_iter()
            .map(move |id| tree.layout(id).unwrap().location.x as usize)
    };
    row_x.flat_map(move |x| {
        (0..scene.rows).map(move |row| {
            (
                24 + x,
                scene.y + row * (scene.height + scene.gap_y),
                scene.width,
                scene.height,
            )
        })
    })
}

const PAGE_LINES: [&str; 4] = [
    "Keep the original page visible while preparing the replacement buffer.",
    "Measure rasterization, text shaping, layout, and semantic tree updates.",
    "Use the same visible scene for every component and keep font I/O outside.",
    "A ready frame goes through the headless presentation and release cycle.",
];

fn paint(pixels: &mut [[u8; 4]], rects: impl Iterator<Item = Rect>) {
    #[cfg(not(feature = "raster"))]
    {
        pixels.fill(BACKGROUND);
        for (x, y, w, h) in rects {
            for row in pixels.chunks_exact_mut(SIZE.width).skip(y).take(h) {
                row[x..x + w].fill(CARD);
            }
        }
    }

    #[cfg(feature = "raster")]
    {
        use tiny_skia::{Color, Paint, PixmapMut, Rect, Transform};
        let mut pixmap = PixmapMut::from_bytes(
            pixels.as_flattened_mut(),
            SIZE.width as u32,
            SIZE.height as u32,
        )
        .unwrap();
        pixmap.fill(Color::from_rgba8(
            BACKGROUND[0],
            BACKGROUND[1],
            BACKGROUND[2],
            255,
        ));
        let mut paint = Paint::default();
        paint.set_color_rgba8(CARD[0], CARD[1], CARD[2], 255);
        for (x, y, w, h) in rects {
            let rect = Rect::from_xywh(x as f32, y as f32, w as f32, h as f32).unwrap();
            pixmap.fill_rect(rect, &paint, Transform::identity(), None);
        }
    }
}

fn blend(pixels: &mut [[u8; 4]], x: i32, y: i32, color: [u8; 4]) {
    if !(0..SIZE.width as i32).contains(&x) || !(0..SIZE.height as i32).contains(&y) {
        return;
    }
    let dest = &mut pixels[y as usize * SIZE.width + x as usize];
    let alpha = u16::from(color[3]);
    for channel in 0..3 {
        dest[channel] =
            ((u16::from(color[channel]) * alpha + u16::from(dest[channel]) * (255 - alpha) + 127)
                / 255) as u8;
    }
}

#[cfg(not(feature = "text"))]
fn draw_text(pixels: &mut [[u8; 4]], sample: &str, line_height: i32) {
    use noto_sans_mono_bitmap::{FontWeight, RasterHeight, get_raster};

    for (line, label) in sample.lines().enumerate() {
        let mut x = 24;
        for ch in label.chars() {
            let glyph = get_raster(ch, FontWeight::Regular, RasterHeight::Size16).unwrap();
            for (dy, row) in glyph.rows().enumerate() {
                for (dx, alpha) in row.iter().copied().enumerate() {
                    blend(
                        pixels,
                        x + dx as i32,
                        25 + line as i32 * line_height + dy as i32,
                        [INK[0], INK[1], INK[2], alpha],
                    );
                }
            }
            x += glyph.width() as i32;
        }
    }
}

#[cfg(feature = "text")]
struct Text {
    fonts: cosmic_text::FontSystem,
    cache: cosmic_text::SwashCache,
}

#[cfg(feature = "text")]
impl Text {
    fn new() -> Self {
        let dir = std::env::var_os("GUI_SPIKE_FONT_DIR").expect("set GUI_SPIKE_FONT_DIR");
        let dir = std::path::Path::new(&dir);
        let mut db = cosmic_text::fontdb::Database::new();
        for font in [
            "NotoSans-Regular.ttf",
            "NotoSansArabic-Regular.ttf",
            "NotoColorEmoji.ttf",
        ] {
            let data = std::fs::read(dir.join(font)).unwrap();
            db.load_font_data(data);
        }
        assert_eq!(db.faces().count(), 3);
        db.set_sans_serif_family("Noto Sans");
        Self {
            fonts: cosmic_text::FontSystem::new_with_locale_and_db("en-US".into(), db),
            cache: cosmic_text::SwashCache::new(),
        }
    }

    fn draw(&mut self, pixels: &mut [[u8; 4]], sample: &str, metrics: (f32, f32), height: f32) {
        use cosmic_text::{Attrs, Buffer, Color, Metrics, Shaping};
        let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(metrics.0, metrics.1));
        buffer.set_size(Some(750.0), Some(height));
        buffer.set_text(sample, &Attrs::new(), Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut self.fonts, false);
        assert!(
            buffer
                .layout_runs()
                .flat_map(|run| run.glyphs)
                .all(|glyph| glyph.glyph_id != 0)
        );
        buffer.draw(
            &mut self.fonts,
            &mut self.cache,
            Color::rgb(INK[0], INK[1], INK[2]),
            |x, y, _, _, color| blend(pixels, 24 + x, 15 + y, color.as_rgba()),
        );
    }
}

#[cfg(feature = "accessibility")]
fn semantics(rects: impl Iterator<Item = Rect>) {
    use accesskit::{Node, NodeId, Rect, Role, Tree, TreeUpdate};

    let root = NodeId(0);
    let mut window = Node::new(Role::Window);
    window.set_label(TEXT);
    let mut nodes = Vec::new();
    let mut children = Vec::new();
    for (index, (x, y, width, height)) in rects.enumerate() {
        let mut button = Node::new(Role::Button);
        button.set_label(format!("Page {}", index + 1));
        button.set_bounds(Rect::new(
            x as f64,
            y as f64,
            (x + width) as f64,
            (y + height) as f64,
        ));
        let id = NodeId(index as u64 + 1);
        children.push(id);
        nodes.push((id, button));
    }
    window.set_children(children);
    nodes.push((root, window));
    black_box(TreeUpdate {
        nodes,
        tree: Some(Tree::new(root)),
        focus: NodeId(1),
    });
}

fn measure(mut frame: impl FnMut()) -> (u128, u128) {
    let mut samples = [0; SAMPLES];
    for _ in 0..30 {
        frame();
    }
    for sample in &mut samples {
        let start = Instant::now();
        frame();
        *sample = start.elapsed().as_nanos();
    }
    samples.sort_unstable();
    (samples[SAMPLES / 2], samples[SAMPLES * 95 / 100 - 1])
}

fn main() {
    let arg = std::env::args_os().nth(1);
    let page = arg.as_deref().is_some_and(|arg| arg == "--page");
    let scene = if page { PAGE } else { LIGHT };
    let sample = if page {
        PAGE_LINES
            .iter()
            .cycle()
            .take(26)
            .copied()
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        TEXT.to_owned()
    };
    let mut surface = Headless::new(SIZE).unwrap();
    let mut copy = vec![[0; 4]; SIZE.width * SIZE.height];
    #[cfg(feature = "text")]
    let mut text = Text::new();
    let (median, p95) = measure(|| {
        let frame = surface.acquire().unwrap();
        let rects: Vec<_> = rectangles(scene).collect();
        paint(frame.pixels, rects.iter().copied());
        #[cfg(feature = "text")]
        text.draw(
            frame.pixels,
            &sample,
            if page { (16.0, 21.0) } else { (24.0, 36.0) },
            if page { 560.0 } else { 95.0 },
        );
        #[cfg(not(feature = "text"))]
        draw_text(frame.pixels, &sample, 21);
        #[cfg(feature = "accessibility")]
        semantics(rects.iter().copied());
        let id = frame.id;
        surface
            .commit(
                id,
                Damage {
                    x: 0,
                    y: 0,
                    size: SIZE,
                },
            )
            .unwrap();
        surface.signal_acquire(id).unwrap();
        surface.present(id, 1).unwrap();
        if page {
            copy.copy_from_slice(surface.pixels(id).unwrap());
            black_box(&copy);
        } else {
            black_box(surface.pixels(id).unwrap());
        }
        surface.release(id).unwrap();
    });
    print!("median_ns={median} p95_ns={p95}");
    if page {
        let source = vec![[1; 4]; SIZE.width * SIZE.height];
        let (median, p95) = measure(|| {
            copy.copy_from_slice(black_box(&source));
            black_box(&copy);
        });
        print!(" copy_median_ns={median} copy_p95_ns={p95}");
    }
    println!();
    if let Some(path) = arg.filter(|_| !page) {
        let frame = surface.acquire().unwrap();
        paint(frame.pixels, rectangles(LIGHT));
        #[cfg(feature = "text")]
        text.draw(
            frame.pixels,
            "Document preview\nالعربية   🎨 🙂",
            (24.0, 36.0),
            95.0,
        );
        #[cfg(not(feature = "text"))]
        draw_text(frame.pixels, TEXT, 21);
        let id = frame.id;
        surface
            .commit(
                id,
                Damage {
                    x: 0,
                    y: 0,
                    size: SIZE,
                },
            )
            .unwrap();
        surface.signal_acquire(id).unwrap();
        surface.present(id, 1).unwrap();
        let pixels = surface.pixels(id).unwrap();
        let mut ppm = format!("P6\n{} {}\n255\n", SIZE.width, SIZE.height).into_bytes();
        ppm.extend(pixels.iter().flat_map(|pixel| pixel[..3].iter().copied()));
        std::fs::write(path, ppm).unwrap();
        surface.release(id).unwrap();
    }
}
