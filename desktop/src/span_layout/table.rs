use super::*;

pub(crate) fn render_table(
    src: &str,
    block: &MdBlock,
    grid: &markdown::TableGrid,
    fs: &mut FontSystem,
    pal: &Palette,
    cfg: &Config,
    body_size: f32,
    block_y: f32,
    width: f32,
    texts: &mut Vec<LaidText>,
    buffers: &mut Vec<Arc<Buffer>>,
    maths: &mut Vec<PlacedMath>,
) -> (f32, BlockDecor) {
    let rows = &grid.rows;
    let ncols = rows.iter().map(|r| r.cells.len()).max().unwrap_or(1).max(1);
    if rows.is_empty() {
        return (0.0, BlockDecor::None);
    }
    let pad_x = 8.0f32;
    let pad_y = 5.0f32;
    let cell_lh = body_size * 1.5;
    let size = body_size * 0.94;
    let header_rows = rows.iter().take_while(|r| r.head).count();
    struct CellBuild {
        inline: InlineOut,
        height: f32,
    }
    let mut cells: Vec<Vec<CellBuild>> = Vec::new();
    let mut col_widths = vec![36.0f32; ncols];
    for row in rows {
        let is_header = row.head;
        let mut rb = Vec::new();
        for c in 0..ncols {
            let mut inline = InlineOut::new();
            let mut height = cell_lh;
            if let Some(cell) = row.cells.get(c) {
                let spans: Vec<&Span> = block
                    .spans
                    .iter()
                    .filter(|s| {
                        s.byte.start >= cell.byte.start
                            && s.byte.end <= cell.byte.end
                            && !matches!(s.kind, SpanKind::Break { .. })
                    })
                    .collect();
                inline = build_inline(
                    src,
                    &spans,
                    pal,
                    MathCfg {
                        size,
                        line_height: cell_lh,
                        cache_dir: cfg.image_cache_dir,
                        active_math: cfg.active_math,
                    },
                );
                let base = BaseStyle {
                    family: cfg.font_kind,
                    size,
                    line_height: cell_lh,
                    weight: if is_header {
                        Weight::BOLD
                    } else {
                        Weight::NORMAL
                    },
                    color: pal.fg,
                    italic: false,
                };
                let buf = make_buffer(fs, &inline, base, 2000.0, pal);
                let mut natural = 0.0f32;
                for run in buf.layout_runs() {
                    natural = natural.max(run.line_w);
                }
                col_widths[c] = col_widths[c].max(natural + pad_x * 2.0);
                height = buffer_height(&buf, cell_lh);
            }
            rb.push(CellBuild { inline, height });
        }
        cells.push(rb);
    }
    let total: f32 = col_widths.iter().sum();
    if total > width {
        let scale = width / total;
        for w in &mut col_widths {
            *w = (*w * scale).max(24.0);
        }
    }
    let mut col_x = vec![0.0f32; ncols];
    let mut acc = 0.0f32;
    for c in 0..ncols {
        col_x[c] = acc;
        acc += col_widths[c];
    }
    let mut cell_rects = Vec::new();
    let mut row_y = block_y;
    for (r, row_builds) in cells.into_iter().enumerate() {
        let is_header = r < header_rows;
        let mut max_h = cell_lh;
        for cb in &row_builds {
            max_h = max_h.max(cb.height);
        }
        let row_h = max_h + pad_y * 2.0;
        for c in 0..ncols {
            let cw = col_widths[c];
            let cx = col_x[c];
            cell_rects.push([cx, row_y, cw, row_h]);
            if let Some(cb) = row_builds.get(c) {
                let base = BaseStyle {
                    family: cfg.font_kind,
                    size,
                    line_height: cell_lh,
                    weight: if is_header {
                        Weight::BOLD
                    } else {
                        Weight::NORMAL
                    },
                    color: pal.fg,
                    italic: false,
                };
                let inner_w = (cw - pad_x * 2.0).max(16.0);
                let buf = make_buffer(fs, &cb.inline, base, inner_w, pal);
                let text_w = buf
                    .layout_runs()
                    .map(|r| r.line_w)
                    .fold(0.0f32, f32::max)
                    .min(inner_w);
                let align_kind = grid.alignment.get(c).copied().unwrap_or_default();
                let dx = match align_kind {
                    markdown::ColumnAlign::Center => ((inner_w - text_w) * 0.5).max(0.0),
                    markdown::ColumnAlign::Right => (inner_w - text_w).max(0.0),
                    _ => 0.0,
                };
                let starts = line_starts_of(&cb.inline.text);
                let ti = push_text_item(
                    texts,
                    buffers,
                    buf,
                    cx + pad_x + dx,
                    row_y + pad_y,
                    inner_w,
                    cell_lh,
                    cb.inline.map.clone(),
                    starts,
                    cb.inline.bgs(),
                    size,
                    cell_lh,
                );
                collect_math_placements(&cb.inline, texts, buffers, ti, maths);
            }
        }
        row_y += row_h;
    }
    (
        row_y - block_y,
        BlockDecor::Table {
            rows: rows.len(),
            cols: ncols,
            cell_rects,
            header_rows,
        },
    )
}
