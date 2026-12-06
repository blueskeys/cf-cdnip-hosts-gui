//! 矢量图标(单线同族:16px 画布 / 1.6px 描边)与程序图标绘制/PNG 编码

use eframe::egui::{self, Color32, RichText};

// ---------- 导航/按钮矢量图标 ----------

pub(crate) enum NavIcon {
    Link,
    Bolt,
    Gear,
    Lines,
    Gauge,
}

/// 参数化胶囊(链条一节):给定方向/半长/半径的圆角长条轮廓点集
fn capsule_outline(center: egui::Pos2, dir: egui::Vec2, half: f32, r: f32) -> Vec<egui::Pos2> {
    let mut pts = Vec::new();
    let a = center - dir * half;
    let b = center + dir * half;
    let perp = egui::vec2(-dir.y, dir.x);
    let steps = 8;
    for i in 0..=steps {
        let t = -std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * i as f32 / steps as f32;
        pts.push(b + dir * (r * t.cos()) + perp * (r * t.sin()));
    }
    for i in 0..=steps {
        let t = std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * i as f32 / steps as f32;
        pts.push(a + dir * (r * t.cos()) + perp * (r * t.sin()));
    }
    pts
}

pub(crate) fn draw_nav_icon(ui: &egui::Ui, kind: NavIcon, center: egui::Pos2, color: Color32) {
    let s = egui::Stroke::new(1.6_f32, color);
    let pt = ui.painter();
    match kind {
        NavIcon::Link => {
            let d = egui::vec2(
                std::f32::consts::FRAC_1_SQRT_2,
                std::f32::consts::FRAC_1_SQRT_2,
            ); // 45°
            for c in [center - d * 3.2, center + d * 3.2] {
                let points = capsule_outline(c, d, 2.8, 2.0);
                pt.add(egui::Shape::Path(egui::epaint::PathShape {
                    points,
                    closed: true,
                    fill: egui::Color32::TRANSPARENT,
                    stroke: s,
                }));
            }
        }
        NavIcon::Bolt => draw_bolt_at(pt, center, 7.0, s),
        NavIcon::Gauge => {
            // 仪表盘:上半圆表盘(开口向下)+ 右上指针 + 中心点
            let r = 7.0;
            let mut pts: Vec<egui::Pos2> = Vec::new();
            for i in 0..=12 {
                let t = std::f32::consts::PI * i as f32 / 12.0; // 0..π,左→右
                pts.push(center + egui::vec2(-r * t.cos(), -r * t.sin()));
            }
            pt.add(egui::Shape::Path(egui::epaint::PathShape {
                points: pts,
                closed: false,
                fill: egui::Color32::TRANSPARENT,
                stroke: s,
            }));
            let ang: f32 = 0.82; // 指针角(数学角,右上方向)
            let tip = center + egui::vec2(5.0 * ang.cos(), -5.0 * ang.sin());
            pt.line_segment([center, tip], s);
            pt.circle_filled(center, 1.4, color);
        }
        NavIcon::Gear => {
            pt.circle_stroke(center, 3.5, s);
            for k in 0..8 {
                let a = k as f32 * std::f32::consts::FRAC_PI_4;
                let dir = egui::vec2(a.cos(), a.sin());
                pt.line_segment([center + dir * 5.5, center + dir * 7.5], s);
            }
        }
        NavIcon::Lines => {
            for dy in [-5.0, 0.0, 5.0] {
                pt.line_segment(
                    [center + egui::vec2(-6.0, dy), center + egui::vec2(6.0, dy)],
                    s,
                );
            }
        }
    }
}

/// 云朵(品牌图形,Cloudflare 隐喻):三段圆弧 + 底弦,单线描边
pub(crate) fn draw_cloud(ui: &mut egui::Ui, color: Color32, size: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let c = rect.center();
    let s = size / 20.0; // 设计基准 20px 画布
                         // (中心偏移, 半径, 起角, 终角) — 数学角,绘制时 y 取负(屏幕 y 向下)
    let arcs: [((f32, f32), f32, f32, f32); 3] = [
        ((-4.6, 0.6), 2.8, -90.0, -270.0), // 左鼓包:底→左→顶
        ((0.2, -0.8), 4.2, 160.0, 20.0),   // 中大鼓包:左下→顶→右下
        ((4.6, 0.6), 2.9, 90.0, -60.0),    // 右鼓包:顶→右→底
    ];
    let mut pts: Vec<egui::Pos2> = Vec::new();
    for ((cx, cy), r, a0, a1) in arcs {
        let n = 10;
        for i in 0..=n {
            let t = (a0 + (a1 - a0) * i as f32 / n as f32).to_radians();
            pts.push(c + egui::vec2(cx * s + r * s * t.cos(), cy * s - r * s * t.sin()));
        }
    }
    // closepath 底弦连接右下→左下,即云的平底
    ui.painter().add(egui::Shape::Path(egui::epaint::PathShape {
        points: pts,
        closed: true,
        fill: egui::Color32::TRANSPARENT,
        stroke: egui::Stroke::new(1.8_f32, color),
    }));
}

fn draw_bolt_at(pt: &egui::Painter, center: egui::Pos2, r: f32, stroke: egui::Stroke) {
    let pts_rel: [egui::Vec2; 7] = [
        egui::vec2(0.62 * r, -r),
        egui::vec2(-0.55 * r, 0.18 * r),
        egui::vec2(0.02 * r, 0.18 * r),
        egui::vec2(-0.62 * r, r),
        egui::vec2(0.55 * r, -0.18 * r),
        egui::vec2(-0.02 * r, -0.18 * r),
        egui::vec2(0.25 * r, -r),
    ];
    let points: Vec<egui::Pos2> = pts_rel.iter().map(|v| center + *v).collect();
    let shape = egui::epaint::PathShape {
        points,
        closed: true,
        fill: egui::Color32::TRANSPARENT,
        stroke,
    };
    pt.add(egui::Shape::Path(shape));
}

pub(crate) fn maybe_dim(t: &str, dim: bool) -> RichText {
    if dim {
        RichText::new(t).weak()
    } else {
        RichText::new(t)
    }
}

pub(crate) fn fmt_elapsed(d: std::time::Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}", s / 60, s % 60)
}

// ---------- 窗口图标(绿色圆角方块 + 白色闪电,与品牌图形一致) ----------

pub(crate) fn window_icon() -> Option<egui::IconData> {
    let rgba = icon_rgba_64();
    Some(egui::IconData {
        rgba,
        width: 64,
        height: 64,
    })
}

/// 64x64 程序图标 RGBA(窗口图标与托盘图标共用同一绘制)
pub fn icon_rgba_64() -> Vec<u8> {
    icon_rgba(64)
}

/// 任意尺寸程序图标 RGBA:几何按 64px 基准等比缩放,各尺寸原生绘制
/// (hicolor 图标用,避免缩放模糊;64 时与窗口/托盘图标完全一致)
pub fn icon_rgba(size: u32) -> Vec<u8> {
    let s = size as i32;
    let k = size as f32 / 64.0;
    let mut rgba = vec![0u8; (s * s * 4) as usize];
    let in_round_rect = |x: f32, y: f32| -> bool {
        let (r, m) = (14.0 * k, 3.0 * k);
        let max = s as f32 - m;
        if x < m || x > max || y < m || y > max {
            return false;
        }
        let (cx, cy) = ((x - m).min(max - x), (y - m).min(max - y));
        if cx > r || cy > r {
            return true;
        }
        (cx - r).hypot(cy - r) <= r
    };
    let bolt: [(f32, f32); 7] = [
        (41.0, 6.0),
        (20.0, 37.0),
        (30.0, 37.0),
        (23.0, 58.0),
        (46.0, 25.0),
        (34.0, 25.0),
        (44.0, 6.0),
    ];
    let bolt: [(f32, f32); 7] = bolt.map(|(x, y)| (x * k, y * k));
    let in_poly = |px: f32, py: f32| -> bool {
        let mut inside = false;
        let mut j = bolt.len() - 1;
        for i in 0..bolt.len() {
            let (xi, yi) = bolt[i];
            let (xj, yj) = bolt[j];
            if ((yi > py) != (yj > py)) && (px < (xj - xi) * (py - yi) / (yj - yi) + xi) {
                inside = !inside;
            }
            j = i;
        }
        inside
    };
    for y in 0..s {
        for x in 0..s {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let (r, g, b, a) = if in_round_rect(fx, fy) {
                if in_poly(fx, fy) {
                    (255, 255, 255, 255)
                } else {
                    (0x22, 0xC5, 0x5E, 255)
                }
            } else {
                (0, 0, 0, 0)
            };
            let i = ((y * s + x) * 4) as usize;
            rgba[i] = r;
            rgba[i + 1] = g;
            rgba[i + 2] = b;
            rgba[i + 3] = a;
        }
    }
    rgba
}

/// 极简 PNG 编码(RGBA8,零依赖):deflate 用 stored(无压缩)块,
/// 图标体积可接受,换来不引 PNG 库。chunk 需要 CRC32,zlib 尾需要 Adler32。
pub fn png_encode_rgba(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        // IEEE 802.3 多项式(逐位计算,图标量级足够快)
        let mut crc = 0xFFFF_FFFFu32;
        for &b in data {
            crc ^= b as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }
    fn adler32(data: &[u8]) -> u32 {
        let (mut a, mut b) = (1u32, 0u32);
        for &byte in data {
            a = (a + byte as u32) % 65521;
            b = (b + a) % 65521;
        }
        (b << 16) | a
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let mut crc_input = Vec::with_capacity(4 + data.len());
        crc_input.extend_from_slice(kind);
        crc_input.extend_from_slice(data);
        out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
    }

    let mut out = Vec::with_capacity(rgba.len() + rgba.len() / 16 + 128);
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);

    // IHDR:宽、高、位深 8、颜色类型 6(RGBA)、压缩 0、滤波 0、隔行 0
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);

    // 行数据:每行前置滤波字节 0
    let stride = (w as usize) * 4;
    let mut raw = Vec::with_capacity((stride + 1) * h as usize);
    for row in 0..h as usize {
        raw.push(0u8);
        raw.extend_from_slice(&rgba[row * stride..(row + 1) * stride]);
    }

    // zlib 流:头 0x78 0x01 + stored 块(每块 ≤ 65535 字节)+ Adler32
    let mut z = Vec::with_capacity(raw.len() + raw.len() / 65535 * 5 + 16);
    z.extend_from_slice(&[0x78, 0x01]);
    let mut off = 0usize;
    while off < raw.len() {
        let n = (raw.len() - off).min(65535);
        let last = off + n == raw.len();
        // stored 块头:BFINAL(1bit)+ BTYPE=00,字节对齐后即 0x00/0x01
        z.push(if last { 1 } else { 0 });
        z.extend_from_slice(&(n as u16).to_le_bytes());
        z.extend_from_slice(&(!(n as u16)).to_le_bytes());
        z.extend_from_slice(&raw[off..off + n]);
        off += n;
    }
    if raw.is_empty() {
        // 空数据兜底:单个空 stored 块
        z.push(1);
        z.extend_from_slice(&0u16.to_le_bytes());
        z.extend_from_slice(&(!0u16).to_le_bytes());
    }
    z.extend_from_slice(&adler32(&raw).to_be_bytes());
    chunk(&mut out, b"IDAT", &z);

    chunk(&mut out, b"IEND", &[]);
    out
}
