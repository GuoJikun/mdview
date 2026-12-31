use super::*;

impl AppState {
    /// Tab / Shift+Tab：在当前表格里跨一格。
    pub(super) fn table_move_cell(&mut self, delta: i32) -> Vec<Effect> {
        let Some((id, _, row, col)) = self.caret_table_cell() else {
            return Vec::new();
        };
        let src = self.document.text();
        let grid = self.parsed.blocks[id].table.as_ref().unwrap();
        let target = if delta > 0 {
            grid.next_cell(row, col)
        } else {
            grid.prev_cell(row, col)
        };
        let Some((row, col)) = target else {
            return Vec::new();
        };
        let Some(byte) = grid.caret_byte(&src, row, col) else {
            return Vec::new();
        };
        let Some(global) = self.layout.stop_at_byte(byte, Gravity::Upstream) else {
            return Vec::new();
        };
        self.selection = Selection::caret(global);
        vec![self.cursor_effect()]
    }

    /// 表格源码按行切开。块区间已去掉尾部换行，所以最后一行不带 `\n`。
    ///
    /// 行尾的 `\r` 一并去掉：CRLF 文件里它会被 `delimiter_cells` 当成一列，
    /// 插/删列时把 `| --- |` 写成 `| --- | --- |\r|`，整张表退化成段落。
    /// 拼回去时由 [`Self::line_break`] 还原原来的行尾符。
    pub(super) fn table_lines(src: &str, range: &Range<usize>) -> Vec<String> {
        let mut out = Vec::new();
        let mut start = range.start;
        for index in range.start..range.end {
            if src.as_bytes().get(index) == Some(&b'\n') {
                out.push(src[start..index].trim_end_matches('\r').to_owned());
                start = index + 1;
            }
        }
        if start < range.end {
            out.push(src[start..range.end].trim_end_matches('\r').to_owned());
        }
        out
    }

    /// 这个块用的是什么行尾符。整块替换时沿用原文，别把 CRLF 文件悄悄改成 LF。
    pub(super) fn line_break(src: &str, range: &Range<usize>) -> &'static str {
        if src
            .get(range.clone())
            .is_some_and(|text| text.contains("\r\n"))
        {
            "\r\n"
        } else {
            "\n"
        }
    }

    /// 文档整体的行尾符：看第一个换行符前面是不是 `\r`。
    ///
    /// 插入**新块**时用这个而不是 [`Self::line_break`]：当前块可能只有一行
    /// 文字（块范围里根本没有换行），按块判定会把 CRLF 文件的新块写成 LF。
    pub(super) fn document_line_break(src: &str) -> &'static str {
        match src.find('\n') {
            Some(index) if index > 0 && src.as_bytes()[index - 1] == b'\r' => "\r\n",
            _ => "\n",
        }
    }

    /// 按原文行尾符把行拼回去，同时给出每行在结果里的起始偏移。
    pub(super) fn join_lines(eol: &str, lines: &[String]) -> (String, Vec<usize>) {
        let capacity = lines.iter().map(|line| line.len() + eol.len()).sum();
        let mut text = String::with_capacity(capacity);
        let mut starts = Vec::with_capacity(lines.len());
        for (index, line) in lines.iter().enumerate() {
            if index > 0 {
                text.push_str(eol);
            }
            starts.push(text.len());
            text.push_str(line);
        }
        (text, starts)
    }

    /// 逻辑行号 → 源码行号。表格第 0 行是表头，第 1 行是 `---` 分隔行。
    pub(super) fn table_source_row(row: usize) -> usize {
        if row == 0 { 0 } else { row + 1 }
    }

    /// 整块替换表格源码，并把光标放到新表格第 `line` 行的第 `col` 格。
    ///
    /// 光标偏移是**新文本内**的，所以必须走 [`Self::replace_block_text`]：
    /// 按旧文档换算的话，行数一变（插行/删行）光标就落到别的行。
    pub(super) fn replace_table(
        &mut self,
        block: usize,
        lines: &[String],
        line: usize,
        col: usize,
    ) -> Vec<Effect> {
        let src = self.document.text();
        let block_range = self.parsed.blocks[block].byte.clone();
        let (new_text, starts) = Self::join_lines(Self::line_break(&src, &block_range), lines);
        let line_start = starts.get(line).copied().unwrap_or(0);
        let line_text = lines.get(line).map(String::as_str).unwrap_or("");
        // 光标落在第 col 个 `|` 之后、跳过填充空格
        let mut cell_byte = line_start;
        let mut relative = 0usize;
        let mut pipes = 0usize;
        for (offset, ch) in line_text.char_indices() {
            if ch == '|' {
                pipes += 1;
                if pipes == col + 1 {
                    cell_byte = line_start + offset + 1;
                    relative = offset + 1;
                    break;
                }
            }
        }
        while line_text.as_bytes().get(relative) == Some(&b' ') {
            cell_byte += 1;
            relative += 1;
        }
        self.replace_block_text(block_range, &new_text, cell_byte)
    }

    /// Tab / Shift+Tab：**行级缩进命令**，不是「输入两个空格」。
    ///
    /// 有选区时选区只决定动哪几行，一个字都不改（Tab 加一级、Shift+Tab 减一级，
    /// 严格互逆）；无选区时只动光标所在行。
    ///
    /// 缩进量按行首标记的宽度算：`- ` 是 2、`1. ` 是 3、`10. ` 是 4。固定两格对
    /// 有序列表是不够的——`1. 甲\n  2. 乙` 解析出来层级仍是 0，用户看到缩进却
    /// 没嵌套。引用块里的列表（`> - 甲`）则要把空格插在 `> ` 之后，插在行首
    /// 会把整个引用缩进去。
    pub(super) fn table_insert_row(&mut self, after: bool) -> Vec<Effect> {
        let Some((id, _, row, _)) = self.caret_table_cell() else {
            return Vec::new();
        };
        let src = self.document.text();
        let block_range = self.parsed.blocks[id].byte.clone();
        let Some(cols) = self.parsed.blocks[id]
            .table
            .as_ref()
            .and_then(|grid| grid.rows.first())
            .map(|row| row.cells.len())
        else {
            return Vec::new();
        };
        if cols == 0 {
            return Vec::new();
        }
        let mut lines = Self::table_lines(&src, &block_range);
        // 表头后面必须紧接分隔行，新行只能插到分隔行之后（源码第 2 行）
        let at = if row == 0 {
            2
        } else {
            Self::table_source_row(row) + usize::from(after)
        };
        if at > lines.len() {
            return Vec::new();
        }
        let target_line = if row == 0 {
            at
        } else if after {
            at - 1
        } else {
            at
        };
        lines.insert(at, Self::blank_row(cols));
        self.replace_table(id, &lines, target_line, 0)
    }

    /// 表格里的回车：在当前行**下面**加一行，光标落到新行第一格。
    ///
    /// 与工具条的「插入行」不同，这里光标必须跟到新行——用户按回车就是想接着往下填。
    pub(super) fn table_newline(&mut self) -> Vec<Effect> {
        let Some((id, _, row, _)) = self.caret_table_cell() else {
            return Vec::new();
        };
        let src = self.document.text();
        let block_range = self.parsed.blocks[id].byte.clone();
        let Some(cols) = self.parsed.blocks[id]
            .table
            .as_ref()
            .and_then(|grid| grid.rows.first())
            .map(|row| row.cells.len())
        else {
            return Vec::new();
        };
        if cols == 0 {
            return Vec::new();
        }
        let mut lines = Self::table_lines(&src, &block_range);
        // 表头之后的第一行是分隔行，新行要排在它下面
        let at = if row == 0 {
            2
        } else {
            Self::table_source_row(row) + 1
        };
        if at > lines.len() {
            return Vec::new();
        }
        lines.insert(at, Self::blank_row(cols));
        self.replace_table(id, &lines, at, 0)
    }

    pub(super) fn table_delete_row(&mut self) -> Vec<Effect> {
        let Some((id, _, row, _)) = self.caret_table_cell() else {
            return Vec::new();
        };
        let src = self.document.text();
        let block = &self.parsed.blocks[id];
        let line = Self::table_source_row(row);
        // 表头与分隔行不能删，否则整张表就废了
        if line < 2 {
            return Vec::new();
        }
        let mut lines = Self::table_lines(&src, &block.byte);
        if line >= lines.len() {
            return Vec::new();
        }
        lines.remove(line);
        let target = if lines.len() > 2 {
            (line - 1).max(2).min(lines.len() - 1)
        } else {
            0
        };
        self.replace_table(id, &lines, target, 0)
    }

    /// 按当前列给数据行排序，表头与分隔行原地不动。
    ///
    /// 只搬**整行源码**，不重新拼单元格：`\|` 转义、行内代码、对齐空格、行尾
    /// 全都不动，撤销栈里也是一次事务。这样做还有个好处——GFM 的对齐写在分隔行，
    /// 行序变化不会破坏它。
    ///
    /// 判据：两行都能读成数字就按数值比（`10` 排在 `9` 之后，而不是按字符串
    /// 排在 `9` 前面）；否则按不区分大小写的字典序。两种判据不混用，一行数字、
    /// 一行文字时统一退回字典序，顺序才是可预期的。
    pub(super) fn table_sort_column(&mut self, descending: bool) -> Vec<Effect> {
        let Some((id, _, caret_row, col)) = self.caret_table_cell() else {
            return Vec::new();
        };
        let src = self.document.text();
        let block = &self.parsed.blocks[id];
        let Some(grid) = block.table.as_ref() else {
            return Vec::new();
        };
        if grid.rows.len() < 3 || col >= grid.rows[0].cells.len() {
            return Vec::new();
        }
        let mut lines = Self::table_lines(&src, &block.byte);
        // 数据行与源码行必须一一对应。对不上说明这张表有本函数不认识的形态
        // （比如单元格里混进了换行），那就不排——把表改坏比如实说「不支持」更糟。
        if lines.len() != grid.rows.len() + 1 {
            return Vec::new();
        }
        let cell_text = |row: usize| -> &str {
            grid.rows[row]
                .cells
                .get(col)
                .and_then(|cell| src.get(cell.byte.clone()))
                .unwrap_or("")
                .trim()
        };
        let mut order: Vec<usize> = (1..grid.rows.len()).collect();
        order.sort_by(|&a, &b| {
            let (left, right) = (cell_text(a), cell_text(b));
            let cmp = match (Self::table_number(left), Self::table_number(right)) {
                (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal),
                _ => left.to_lowercase().cmp(&right.to_lowercase()),
            };
            if descending { cmp.reverse() } else { cmp }
        });
        let sorted: Vec<String> = order
            .iter()
            .map(|&row| lines[Self::table_source_row(row)].clone())
            .collect();
        for (index, line) in sorted.into_iter().enumerate() {
            lines[2 + index] = line;
        }
        // 光标跟着原来那一行走：它排到第几名，就停在第几行同一列，接着输数字
        // 不会跳回表头。
        let target = order
            .iter()
            .position(|&row| row == caret_row)
            .map_or(2, |position| 2 + position);
        self.replace_table(id, &lines, target, col)
    }

    /// 排序用的数字：**整串**都得是数字才算，`10 个` 仍按文本排。
    ///
    /// `f64::parse` 会接受 `NaN` / `inf`，这两个参与比较没有全序，直接当文本处理。
    pub(super) fn table_number(text: &str) -> Option<f64> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return None;
        }
        trimmed
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
    }

    /// 用 `TableGrid` 记下的单元格区间取出每行原文。
    ///
    /// 不能按 `|` 切分源码：GFM 允许 `\|` 转义竖线，行内代码里的 `|`
    /// （`` `a|b` ``）也不该当列边界。`TableCell::byte` 由解析器给出，只切真正的列边界。
    pub(super) fn grid_cells<'a>(src: &'a str, grid: &TableGrid) -> Vec<Vec<&'a str>> {
        grid.rows
            .iter()
            .map(|row| {
                row.cells
                    .iter()
                    .map(|cell| src.get(cell.byte.clone()).unwrap_or(""))
                    .collect()
            })
            .collect()
    }

    /// 分隔行（`| --- | :---: |`）不是 `TableGrid` 的行：pulldown 不给它发单元格事件。
    /// 这一行只可能由 `-`、`:`、空白和竖线组成，不存在转义竖线，按 `|` 拆是安全的。
    pub(super) fn delimiter_cells(line: &str) -> Vec<&str> {
        let mut parts: Vec<&str> = line.split('|').collect();
        if parts.first() == Some(&"") {
            parts.remove(0);
        }
        if parts.last() == Some(&"") {
            parts.pop();
        }
        parts
    }

    /// 把若干单元格原文拼回 `|a|b|`，同时给出每格在新行里的起始偏移。
    pub(super) fn join_row(cells: &[&str]) -> (String, Vec<usize>) {
        let capacity = 2 + cells.iter().map(|cell| cell.len() + 1).sum::<usize>();
        let mut line = String::with_capacity(capacity);
        let mut starts = Vec::with_capacity(cells.len());
        line.push('|');
        for cell in cells {
            starts.push(line.len());
            line.push_str(cell);
            line.push('|');
        }
        (line, starts)
    }

    /// 单元格内的光标落点：跳过左侧填充空格；空格填满整格时退回格内最后一个字节。
    /// 与 `TableGrid::caret_byte` 的「空单元格」规则一致。
    pub(super) fn cell_caret(cell: &str) -> usize {
        let lead = cell.len() - cell.trim_start_matches([' ', '\t']).len();
        lead.min(cell.len().saturating_sub(1))
    }

    pub(super) fn table_insert_column(&mut self, after: bool) -> Vec<Effect> {
        let Some((id, _, row, col)) = self.caret_table_cell() else {
            return Vec::new();
        };
        let src = self.document.text();
        let raw = Self::table_lines(&src, &self.parsed.blocks[id].byte);
        // 第 0 行表头、第 1 行分隔行
        let Some(delimiter_line) = raw.get(1) else {
            return Vec::new();
        };
        let delimiter = Self::delimiter_cells(delimiter_line);
        let Some(grid) = self.parsed.blocks[id].table.as_ref() else {
            return Vec::new();
        };
        let rows = Self::grid_cells(&src, grid);
        let block_range = self.parsed.blocks[id].byte.clone();
        if rows.is_empty() {
            return Vec::new();
        }

        let at = col + usize::from(after);
        let caret_line = Self::table_source_row(row);
        let mut lines: Vec<String> = Vec::with_capacity(rows.len() + 1);
        let mut caret_starts: Vec<usize> = Vec::new();

        // 表头
        let mut cells = rows[0].clone();
        cells.insert(at.min(cells.len()), "  ");
        let (line, starts) = Self::join_row(&cells);
        if caret_line == 0 {
            caret_starts = starts;
        }
        lines.push(line);

        // 分隔行：新列补一个 `---`，否则整张表不再是表格
        let mut cells = delimiter;
        cells.insert(at.min(cells.len()), " --- ");
        lines.push(format!("|{}|", cells.join("|")));

        // 数据行
        for (index, row_cells) in rows.iter().enumerate().skip(1) {
            let mut cells = row_cells.clone();
            cells.insert(at.min(cells.len()), "  ");
            let (line, starts) = Self::join_row(&cells);
            if index + 1 == caret_line {
                caret_starts = starts;
            }
            lines.push(line);
        }

        let Some(&start) = caret_starts.get(at).or_else(|| caret_starts.last()) else {
            return Vec::new();
        };
        let (new_text, starts) = Self::join_lines(Self::line_break(&src, &block_range), &lines);
        let line_start = starts.get(caret_line).copied().unwrap_or(0);
        // 新插入的格是两格空格，光标落在格内（空单元格的通行落点）
        let caret = line_start + start + Self::cell_caret("  ");
        self.replace_block_text(block_range, &new_text, caret)
    }

    pub(super) fn table_delete_column(&mut self) -> Vec<Effect> {
        let Some((id, _, row, col)) = self.caret_table_cell() else {
            return Vec::new();
        };
        let src = self.document.text();
        let raw = Self::table_lines(&src, &self.parsed.blocks[id].byte);
        let Some(delimiter_line) = raw.get(1) else {
            return Vec::new();
        };
        let delimiter = Self::delimiter_cells(delimiter_line);
        let Some(grid) = self.parsed.blocks[id].table.as_ref() else {
            return Vec::new();
        };
        let rows = Self::grid_cells(&src, grid);
        let block_range = self.parsed.blocks[id].byte.clone();
        // 只剩一列时删掉就不成表了
        if rows.first().is_none_or(|cells| cells.len() <= 1) || col >= rows[0].len() {
            return Vec::new();
        }

        let caret_line = Self::table_source_row(row);
        let mut lines: Vec<String> = Vec::with_capacity(rows.len() + 1);
        let mut caret_starts: Vec<usize> = Vec::new();
        let mut caret_cells: Vec<&str> = Vec::new();

        // 表头
        let mut cells = rows[0].clone();
        cells.remove(col);
        let (line, starts) = Self::join_row(&cells);
        if caret_line == 0 {
            caret_starts = starts;
            caret_cells = cells;
        }
        lines.push(line);

        // 分隔行
        let mut cells = delimiter;
        if col < cells.len() {
            cells.remove(col);
        }
        lines.push(format!("|{}|", cells.join("|")));

        // 数据行（个别行可能比表头短，越界就原样保留）
        for (index, row_cells) in rows.iter().enumerate().skip(1) {
            let mut cells = row_cells.clone();
            if col < cells.len() {
                cells.remove(col);
            }
            let (line, starts) = Self::join_row(&cells);
            if index + 1 == caret_line {
                caret_starts = starts;
                caret_cells = cells;
            }
            lines.push(line);
        }

        let Some(&start) = caret_starts
            .get(col.saturating_sub(1))
            .or_else(|| caret_starts.last())
        else {
            return Vec::new();
        };
        let target = col
            .saturating_sub(1)
            .min(caret_cells.len().saturating_sub(1));
        let cell = caret_cells.get(target).copied().unwrap_or("");
        let (new_text, starts) = Self::join_lines(Self::line_break(&src, &block_range), &lines);
        let line_start = starts.get(caret_line).copied().unwrap_or(0);
        let caret = line_start + start + Self::cell_caret(cell);
        self.replace_block_text(block_range, &new_text, caret)
    }

    pub(super) fn table_delete_allowed(&self, range: &Range<usize>) -> bool {
        let Some(block) = self
            .parsed
            .blocks
            .iter()
            .find(|b| b.byte.start <= range.start && range.start < b.byte.end)
        else {
            return true;
        };
        if !matches!(block.kind, BlockKind::Table) {
            return true;
        }
        let Some(grid) = block.table.as_ref() else {
            return true;
        };
        // 起点不在任何单元格里 = 起点是竖线 / 分隔行 / 换行，属于结构
        let Some((row, col)) = grid.locate(range.start) else {
            return false;
        };
        // 终点越过本格 = 要跨过一根竖线，同样属于结构
        grid.rows[row]
            .cells
            .get(col)
            .is_some_and(|cell| range.end <= cell.byte.end)
    }

    /// char 区间换算成 byte 区间（给 `table_delete_allowed` 这类按 byte 判定的函数用）。
    pub(super) fn span_bytes(&self, span: &Range<usize>) -> Range<usize> {
        self.document.char_to_byte(span.start)..self.document.char_to_byte(span.end)
    }

    /// 这个选区是否被表格结构锁住（跨格选中时禁止删除 / 分段）。
    ///
    /// 整篇选区不算：用户明确要清空文档，此时连表格一起删是预期结果；
    /// 拦住他会变成「按了没反应」，比拆表更难受。
    pub(super) fn table_locked_selection(&self, sel: &Range<usize>) -> bool {
        if sel.start == 0 && sel.end == self.document.len_chars() {
            return false;
        }
        !self.table_delete_allowed(&self.span_bytes(sel))
    }
}
