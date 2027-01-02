//! Small WebAssembly bridge for the demo worker. The host gets temporary
//! views of Rust-owned byte buffers. No filesystem or DB commands are exposed.
use super::*;
use db_io::{ExportOptions, SqlOptions};
use std::cell::RefCell;

#[derive(Deserialize)]
struct DemoExport {
    plan: ExportPlan,
    columns: Vec<String>,
    rows: Vec<Row>,
    ddl: String,
}

fn run(action: &str, input: &[u8]) -> Result<Vec<u8>> {
    use db_core::sync::{compare_rows, compare_schema, Rows, TableDef};
    if action == "syncSchema" {
        let (from, to, source, target): (Driver, Driver, Vec<TableDef>, Vec<TableDef>) =
            serde_json::from_slice(input).map_err(|_| "演示结构参数无效")?;
        serde_json::to_vec(&compare_schema(from, to, source, target)?)
            .map_err(|_| "结构对比失败".into())
    } else if action == "syncRows" {
        let (driver, table, source, target, limit): (Driver, Table, Rows, Rows, usize) =
            serde_json::from_slice(input).map_err(|_| "演示数据参数无效")?;
        serde_json::to_vec(&compare_rows(driver, &table, source, target, limit)?)
            .map_err(|_| "数据比对失败".into())
    } else if action == "syncScript" {
        let (driver, sql): (Driver, String) =
            serde_json::from_slice(input).map_err(|_| "脚本参数无效")?;
        let (preview, parts) = inspect_sync(&sql, driver)?;
        serde_json::to_vec(&(preview, parts)).map_err(|_| "脚本检查失败".into())
    } else if action == "select" {
        let (kind, plan): (db_core::DatabaseKind, db_core::SelectPlan) =
            serde_json::from_slice(input).map_err(|_| "查询参数无效")?;
        serde_json::to_vec(&plan.compile(kind)?).map_err(|_| "生成 SQL 失败".into())
    } else if action == "foreignKeys" {
        let offset = serde_json::from_slice(input).map_err(|_| "外键分页无效")?;
        Ok(Driver::Sqlite
            .dialect()
            .foreign_keys_sql(offset)
            .into_bytes())
    } else if action == "export" {
        let demo: DemoExport = serde_json::from_slice(input).map_err(|_| "导出参数无效")?;
        let registry = demo.plan.registry(Driver::Sqlite)?;
        let mut out = Vec::new();
        if demo.plan.ddl {
            out.extend_from_slice(demo.ddl.as_bytes());
            out.extend_from_slice(b";\n");
        }
        if demo.plan.data {
            let mut options = ExportOptions::new(&demo.columns);
            options.limit = Some(demo.plan.limit);
            options.sql = Some(SqlOptions::new(&demo.plan.tables[0].name));
            registry
                .export(demo.plan.format.key(), &options, demo.rows, &mut out)
                .map_err(|e| e.to_string())?;
        }
        Ok(out)
    } else {
        let format = serde_json::from_str(action).map_err(|_| "文件格式无效")?;
        let sample = preview(&mut &input[..], format, Driver::Sqlite)?;
        serde_json::to_vec(&sample).map_err(|_| "预览失败".into())
    }
}

thread_local! {
    static BUFFER: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

#[no_mangle]
pub extern "C" fn reserve(size: usize) -> *mut u8 {
    BUFFER.with_borrow_mut(|buf| {
        buf.resize(size, 0);
        buf.as_mut_ptr()
    })
}

#[no_mangle]
pub extern "C" fn transfer(header: usize) -> i32 {
    BUFFER.with_borrow_mut(|buf| {
        let (action, data) = buf.split_at(header);
        let result = run(std::str::from_utf8(action).unwrap_or_default(), data);
        let ok = result.is_ok();
        *buf = result.unwrap_or_else(String::into_bytes);
        if ok {
            buf.len() as i32
        } else {
            -(buf.len() as i32)
        }
    })
}

#[no_mangle]
pub extern "C" fn output() -> *const u8 {
    BUFFER.with_borrow(|buf| buf.as_ptr())
}
