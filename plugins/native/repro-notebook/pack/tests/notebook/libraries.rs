//! Notebooks that use the libraries people really use, and Pythons from an environment. A library
//! that this computer lacks is left out, and the test says so.

use std::path::Path;
use std::process::Command;

use lattice_pack_sdk::ErrorCode;
use serde_json::json;

use crate::{file, letters, printed, Fallible, Workspace};

const DATA: &str = "날짜,지역,상품,금액\n2026-01-03,서울,사과,12000\n2026-01-20,부산,배,8000\n2026-02-02,서울,배,15500\n2026-02-11,대구,사과,\n";

fn has(library: &str) -> bool {
    let found = Command::new("python3")
        .args(["-c", &format!("import {library}")])
        .output()
        .is_ok_and(|output| output.status.success());
    if !found {
        eprintln!("left out: this computer has no {library}");
    }
    found
}

#[test]
fn tables_with_korean_data() -> Fallible<()> {
    if !has("pandas") {
        return Ok(());
    }
    let mut cells = [
        "import pandas as pd\nimport numpy as np",
        "df = pd.read_csv('매출.csv', parse_dates=['날짜'])\ndf['월'] = df['날짜'].dt.to_period('M').astype(str)\ndf",
        "월별 = df.pivot_table(index='지역', columns='월', values='금액', aggfunc='sum', fill_value=0)\nprint(월별)",
        "df['금액'] = df['금액'].fillna(df['금액'].median())",
        "x = np.arange(6.0).reshape(2, 3)\nv = x[0]",
        "v[:] = 9",
        "print(x.sum(), df['금액'].sum())",
        "df.groupby('상품')['금액'].describe().to_csv('요약.csv', encoding='utf-8-sig')",
    ];
    let mut workspace = Workspace::default();
    let first = workspace.run(&cells, &[("매출.csv", DATA.as_bytes())])?;
    assert_eq!(letters(&first), "rrrrrrrr", "{:#}", first.output["cells"]);
    assert!(
        printed(&first)?.contains("39.0 47500.0"),
        "{}",
        printed(&first)?
    );
    let written = String::from_utf8(file(&first, "분석.ipynb")?.to_vec())?;
    assert!(written.contains("text/html") && written.contains("부산"));
    assert_eq!(
        letters(&workspace.run(&cells, &[("매출.csv", DATA.as_bytes())])?),
        "cccccccc"
    );
    let changes: [(usize, &str); 4] = [
        (7, "df.groupby('지역')['금액'].sum().to_csv('요약.csv')"),
        (5, "v[1:] = 1"),
        (3, "df.loc[df['금액'].isna(), '금액'] = 1"),
        (2, "월별 = df.groupby('월')['금액'].sum()\nprint(월별)"),
    ];
    for (at, cell) in changes {
        cells[at] = cell;
        let kept = workspace.run(&cells, &[("매출.csv", DATA.as_bytes())])?;
        let fresh = Workspace::default().run(&cells, &[("매출.csv", DATA.as_bytes())])?;
        assert_eq!(
            kept.output["run"],
            fresh.output["run"],
            "{cell}: {}",
            letters(&kept)
        );
        assert_eq!(file(&kept, "요약.csv")?, file(&fresh, "요약.csv")?);
        assert!(
            letters(&kept).matches('c').count() >= 3,
            "{cell}: {}",
            letters(&kept)
        );
    }
    let verified = workspace.with(
        "verify",
        &cells,
        &[("매출.csv", DATA.as_bytes())],
        json!({}),
    )?;
    assert_eq!(verified.output["same"], true, "{:#}", verified.output);
    Ok(())
}

#[test]
fn pictures_repeat_to_the_byte() -> Fallible<()> {
    if !has("matplotlib") {
        return Ok(());
    }
    let cells = [
        "import matplotlib.pyplot as plt",
        "plt.bar(['서울', '부산'], [3, 2])\nplt.title('지역별 매출')\nplt.show()",
        "fig, ax = plt.subplots()\nax.plot([1, 4, 9])\nfig.savefig('그림.png')",
    ];
    let mut workspace = Workspace::default();
    let verified = workspace.with("verify", &cells, &[], json!({}))?;
    assert_eq!(verified.output["same"], true, "{:#}", verified.output);
    let run = workspace.run(&cells, &[])?;
    let written = String::from_utf8(file(&run, "분석.ipynb")?.to_vec())?;
    assert_eq!(written.matches("\"image/png\"").count(), 2);
    assert!(file(&run, "그림.png")?.starts_with(b"\x89PNG"));
    assert_eq!(letters(&workspace.run(&cells, &[])?), "ccc");
    Ok(())
}

#[test]
fn an_environment_is_used_and_part_of_the_result() -> Fallible<()> {
    let base = std::env::temp_dir().join(format!("환경-{}", std::process::id()));
    let folder = base.join("venv");
    let made = Command::new("python3")
        .args(["-m", "venv", "--without-pip"])
        .arg(&folder)
        .status();
    if !made.is_ok_and(|status| status.success()) {
        eprintln!("left out: this computer cannot make an environment");
        return Ok(());
    }
    let outcome = check_environment(&folder);
    let refused = Workspace::default().call(
        "run",
        &[("notebook", "분석.ipynb", &crate::notebook(&["1"]))],
        json!({ "python": base }),
    );
    std::fs::remove_dir_all(&base)?;
    outcome?;
    assert_eq!(
        refused?.err().map(|error| error.code),
        Some(ErrorCode::InvalidInput)
    );
    Ok(())
}

fn check_environment(folder: &Path) -> Fallible<()> {
    let wish = json!({ "python": folder });
    let cells = [
        "import sys\nprint(sys.prefix != sys.base_prefix)",
        "import 인사\n인사.말()",
    ];
    let libraries = std::fs::read_dir(folder.join("lib"))?
        .next()
        .ok_or("no library folder")??
        .path()
        .join("site-packages");
    std::fs::write(libraries.join("인사.py"), "def 말():\n    return '안녕'\n")?;
    let info = libraries.join("greeting-1.0.dist-info");
    std::fs::create_dir(&info)?;
    std::fs::write(
        info.join("METADATA"),
        "Metadata-Version: 2.1\nName: greeting\nVersion: 1.0\n",
    )?;
    let mut workspace = Workspace::default();
    let run = workspace.with("run", &cells, &[], wish.clone())?;
    assert_eq!(letters(&run), "rr", "{:#}", run.output);
    assert!(printed(&run)?.contains("True") && printed(&run)?.contains("안녕"));
    assert_eq!(
        letters(&workspace.with("run", &cells, &[], wish.clone())?),
        "cc"
    );
    std::fs::write(
        info.join("METADATA"),
        "Metadata-Version: 2.1\nName: greeting\nVersion: 1.1\n",
    )?;
    let renewed = workspace.with("run", &cells, &[], wish)?;
    assert_eq!(letters(&renewed), "rr");
    assert_eq!(
        renewed.output["cells"][0]["reasons"][0]["kind"],
        "environment"
    );
    Ok(())
}
