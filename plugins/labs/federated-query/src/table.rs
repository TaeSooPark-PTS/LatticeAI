//! Reads a table with one header line from comma-separated text.

/// Column names and rows. Every row has as many cells as there are columns.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Table {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

impl Table {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut lines = cells(text.trim_start_matches('\u{feff}'))?.into_iter();
        let columns = lines.next().ok_or("the table is empty")?;
        let rows: Vec<Vec<String>> = lines.collect();
        if let Some(at) = rows.iter().position(|row| row.len() != columns.len()) {
            return Err(format!("row {} has another number of cells", at + 2));
        }
        Ok(Self { columns, rows })
    }

    /// Place of a column.
    pub fn column(&self, name: &str) -> Result<usize, String> {
        let mut found = self.columns.iter().enumerate();
        found
            .find(|(_, column)| column.trim() == name)
            .map(|(at, _)| at)
            .ok_or_else(|| format!("there is no column `{}`", name.escape_debug()))
    }
}

fn cells(text: &str) -> Result<Vec<Vec<String>>, String> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut letters = text.chars().peekable();
    while let Some(letter) = letters.next() {
        match letter {
            '"' if quoted && letters.peek() == Some(&'"') => {
                letters.next();
                cell.push('"');
            }
            '"' if quoted || cell.is_empty() => quoted = !quoted,
            ',' if !quoted => row.push(std::mem::take(&mut cell)),
            '\r' if !quoted && letters.peek() == Some(&'\n') => {}
            '\n' if !quoted => {
                row.push(std::mem::take(&mut cell));
                rows.push(std::mem::take(&mut row));
            }
            other => cell.push(other),
        }
    }
    if quoted {
        return Err("a quotation mark is not closed".into());
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push(row);
    }
    rows.retain(|row| row.len() > 1 || row.iter().any(|cell| !cell.is_empty()));
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_and_line_ends_are_understood() -> Result<(), String> {
        let table = Table::parse("\u{feff}a,b\r\n\"x, \"\"y\"\"\",1\r\n\n\"two\nlines\",\n")?;
        assert_eq!(table.columns, ["a", "b"]);
        assert_eq!(table.rows, [["x, \"y\"", "1"], ["two\nlines", ""]]);
        assert_eq!(table.column("b"), Ok(1));
        assert!(table.column("c").is_err());
        for bad in ["", "a,b\n1\n", "a\n\"x"] {
            assert!(Table::parse(bad).is_err(), "{bad}");
        }
        Ok(())
    }
}
