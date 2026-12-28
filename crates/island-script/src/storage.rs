//! 每代在插件线程首次访问时打开自己的数据库，随 Lua 回调一起释放。
use crate::{GenerationState, PluginSpec};
use mlua::{Error, ExternalResult, IntoLua, Lua, Result, Table, Value};
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::Value as Json;
use std::{cell::OnceCell, fs, path::PathBuf, rc::Rc, sync::Arc};

struct Store {
    dir: PathBuf,
    generation: Arc<GenerationState>,
    connection: OnceCell<Connection>,
}

impl Store {
    fn db(&self) -> Result<&Connection> {
        if !self.generation.is_active() {
            return Err(Error::runtime("plugin generation has ended"));
        }
        if self.connection.get().is_none() {
            fs::create_dir_all(&self.dir).into_lua_err()?;
            let mut db = Connection::open(self.dir.join("data.db")).into_lua_err()?;
            // 写入可能在换代前开始。由 SQLite 在真正提交时撤销旧代事务。
            let generation = self.generation.clone();
            db.commit_hook(Some(move || !generation.is_active()))
                .into_lua_err()?;
            db.execute_batch("CREATE TABLE IF NOT EXISTS kv (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID")
                .into_lua_err()?;
            self.connection
                .set(db)
                .expect("only the plugin thread initializes storage");
        }
        Ok(self.connection.get().expect("opened above"))
    }
}

fn string(value: Value) -> Result<String> {
    match value {
        Value::String(s) => Ok(s.to_str()?.to_owned()),
        _ => Err(Error::runtime("expected a string key")),
    }
}

fn encode(value: Value, parents: &mut Vec<Table>) -> Result<Json> {
    Ok(match value {
        Value::Boolean(b) => b.into(),
        Value::Integer(i) => i.into(),
        Value::Number(n) if n.is_finite() => n.into(),
        Value::String(s) => Json::String(s.to_str()?.to_owned()),
        Value::Table(t) => {
            // 只检查当前路径，多个字段可以引用同一张子表。
            if parents.iter().any(|p| p.to_pointer() == t.to_pointer()) {
                return Err(Error::runtime("cyclic storage value"));
            }
            parents.push(t.clone());
            let len = t.raw_len();
            let result = if len == 0 {
                let mut object = serde_json::Map::new();
                t.for_each(|k, v| {
                    object.insert(string(k)?, encode(v, parents)?);
                    Ok(())
                })?;
                Json::Object(object)
            } else {
                // Lua 的长度可能跨过空洞，也不计字符串键；不能只序列化数组前缀。
                let mut count = 0;
                t.for_each(|k: Value, _: Value| {
                    if !matches!(k, Value::Integer(i) if i > 0 && i as usize <= len) {
                        return Err(Error::runtime(
                            "expected a dense array or a string-keyed table",
                        ));
                    }
                    count += 1;
                    Ok(())
                })?;
                if count != len {
                    return Err(Error::runtime("expected a dense array"));
                }
                Json::Array(
                    (1..=len)
                        .map(|i| encode(t.raw_get(i)?, parents))
                        .collect::<Result<_>>()?,
                )
            };
            parents.pop();
            result
        }
        _ => {
            return Err(Error::runtime(
                "expected a boolean, finite number, UTF-8 string or table",
            ));
        }
    })
}

fn decode(lua: &Lua, value: Json) -> Result<Value> {
    match value {
        Json::Bool(b) => b.into_lua(lua),
        Json::Number(n) => n.as_f64().into_lua(lua),
        Json::String(s) => s.into_lua(lua),
        Json::Array(items) => {
            let table = lua.create_table_with_capacity(items.len(), 0)?;
            for (i, v) in items.into_iter().enumerate() {
                table.raw_set(i + 1, decode(lua, v)?)?;
            }
            Ok(Value::Table(table))
        }
        Json::Object(fields) => {
            let table = lua.create_table_with_capacity(0, fields.len())?;
            for (k, v) in fields {
                table.raw_set(k, decode(lua, v)?)?;
            }
            Ok(Value::Table(table))
        }
        Json::Null => Err(Error::runtime("null is not a storage value")),
    }
}

const PUT: &str = "INSERT OR REPLACE INTO kv(key,value) VALUES (?1,?2)";

pub(crate) fn table(
    lua: &Lua,
    spec: &PluginSpec,
    generation: &Arc<GenerationState>,
) -> Result<Table> {
    let store = Rc::new(Store {
        dir: spec.storage_dir.clone(),
        generation: generation.clone(),
        connection: OnceCell::new(),
    });
    let api = lua.create_table()?;
    let s = store.clone();
    api.set(
        "get",
        lua.create_function(move |lua, (key, default): (Value, Value)| {
            let text: Option<String> = s
                .db()?
                .query_row("SELECT value FROM kv WHERE key=?1", [string(key)?], |row| {
                    row.get(0)
                })
                .optional()
                .into_lua_err()?;
            let Some(text) = text else { return Ok(default) };
            // 写入端允许嵌套超过 127 层，只对存储值解除 serde_json 读取端的默认限制。
            let mut reader = serde_json::Deserializer::from_str(&text);
            reader.disable_recursion_limit();
            let value = Json::deserialize(&mut reader).into_lua_err()?;
            reader.end().into_lua_err()?;
            decode(lua, value)
        })?,
    )?;
    let s = store.clone();
    api.set(
        "has",
        lua.create_function(move |_, key| {
            s.db()?
                .query_row::<bool, _, _>(
                    "SELECT EXISTS(SELECT 1 FROM kv WHERE key=?1)",
                    [string(key)?],
                    |row| row.get(0),
                )
                .into_lua_err()
        })?,
    )?;
    let s = store.clone();
    api.set(
        "set",
        lua.create_function(move |_, (key, value)| {
            let pair = [string(key)?, encode(value, &mut vec![])?.to_string()];
            s.db()?.execute(PUT, pair).into_lua_err()?;
            Ok(())
        })?,
    )?;
    let s = store.clone();
    api.set(
        "set_many",
        lua.create_function(move |_, values: Table| {
            // 任一项转换或写入失败时，由事务析构回滚整批。
            let tx = s.db()?.unchecked_transaction().into_lua_err()?;
            let mut put = tx.prepare(PUT).into_lua_err()?;
            values.for_each(|key, value| {
                put.execute([string(key)?, encode(value, &mut vec![])?.to_string()])
                    .into_lua_err()?;
                Ok(())
            })?;
            drop(put);
            tx.commit().into_lua_err()
        })?,
    )?;
    let s = store.clone();
    api.set(
        "delete",
        lua.create_function(move |_, key| {
            Ok(s.db()?
                .execute("DELETE FROM kv WHERE key=?1", [string(key)?])
                .into_lua_err()?
                != 0)
        })?,
    )?;
    let s = store.clone();
    api.set(
        "keys",
        lua.create_function(move |_, prefix: Option<Value>| {
            // 从索引下界开始，保留大小写和 %、_、NUL 的字面含义。
            let prefix = prefix.map(string).transpose()?.unwrap_or_default();
            let mut stmt = s
                .db()?
                .prepare("SELECT key FROM kv WHERE key>=?1 ORDER BY key")
                .into_lua_err()?;
            let mut rows = stmt.query([&prefix]).into_lua_err()?;
            let mut keys = Vec::new();
            while let Some(row) = rows.next().into_lua_err()? {
                let key: String = row.get(0).into_lua_err()?;
                if !key.starts_with(&prefix) {
                    break;
                }
                keys.push(key);
            }
            Ok(keys)
        })?,
    )?;
    api.set(
        "clear",
        lua.create_function(move |_, ()| {
            store.db()?.execute("DELETE FROM kv", []).into_lua_err()?;
            Ok(())
        })?,
    )?;
    Ok(api)
}

#[test]
fn retirement_rolls_back_an_open_storage_transaction() {
    let watchdog = crate::watchdog::Watchdog::start().unwrap();
    let generation = GenerationState::register(
        "storage",
        Default::default(),
        &watchdog,
        Arc::default(),
        Arc::default(),
        Arc::default(),
    )
    .unwrap();
    let dir = std::env::temp_dir().join(format!("Island storage {}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let store = Store {
        dir: dir.clone(),
        generation,
        connection: OnceCell::new(),
    };
    let db = store.db().unwrap();
    let tx = db.unchecked_transaction().unwrap();
    tx.execute(PUT, ["n", "1"]).unwrap();
    store.generation.stop();
    assert!(tx.commit().is_err());
    assert_eq!(
        db.query_row("SELECT count(*) FROM kv", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    watchdog.close();
    drop(store);
    fs::remove_dir_all(dir).unwrap();
}
