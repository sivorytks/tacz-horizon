//! Sandboxed Lua 5.4 VM (`piccolo` pure-Rust runtime) for gunpack scripts and inline
//! attachment modifiers `(val, base) -> y`.
//!
//! Only `base`, `math`, `string`, `table`, `utf8`, `bit32`, and a virtual `require` backed by
//! loaded gunpack scripts are exposed; `io`, `os`, `loadfile`, `dofile`, `debug`, and `coroutine`
//! are omitted/removed.

use std::collections::BTreeMap;
use std::sync::Arc;

use piccolo::{Callback, Closure, Executor, Fuel, Lua, StashedExecutor, Table, Value};

use super::{GunPackError, ResourceId, TACZ_NAMESPACE};

/// Default per-call VM fuel budget to prevent infinite loops in third-party gunpack scripts.
const DEFAULT_FUEL_BUDGET: i32 = 100_000;

/// Lua 5.4 shim providing Lua 5.2 / LuaJ `bit32` operations on top of native bitwise operators.
const BIT32_SHIM: &str = r#"
bit32 = {
    band = function(a, b, ...)
        local res = (a or 0xFFFFFFFF) & (b or 0xFFFFFFFF)
        for i = 1, select('#', ...) do
            res = res & select(i, ...)
        end
        return res & 0xFFFFFFFF
    end,
    bor = function(a, b, ...)
        local res = (a or 0) | (b or 0)
        for i = 1, select('#', ...) do
            res = res | select(i, ...)
        end
        return res & 0xFFFFFFFF
    end,
    bxor = function(a, b, ...)
        local res = (a or 0) ~ (b or 0)
        for i = 1, select('#', ...) do
            res = res ~ select(i, ...)
        end
        return res & 0xFFFFFFFF
    end,
    bnot = function(x)
        return (~x) & 0xFFFFFFFF
    end,
    lshift = function(x, disp)
        if disp >= 32 or disp <= -32 then return 0 end
        if disp < 0 then return (x & 0xFFFFFFFF) >> (-disp) end
        return ((x & 0xFFFFFFFF) << disp) & 0xFFFFFFFF
    end,
    rshift = function(x, disp)
        if disp >= 32 or disp <= -32 then return 0 end
        if disp < 0 then return ((x & 0xFFFFFFFF) << (-disp)) & 0xFFFFFFFF end
        return (x & 0xFFFFFFFF) >> disp
    end,
    btest = function(...)
        return bit32.band(...) ~= 0
    end,
}

-- Standard TaCZ fire-mode constants exposed to gunpack scripts.
UNKNOWN = 0
AUTO = 1
SEMI = 2
BURST = 3

-- Ensure table.insert / table.remove exist in piccolo 0.3.
table = table or {}
if table.insert == nil then
    function table.insert(list, pos, value)
        if value == nil then
            list[#list + 1] = pos
        else
            for i = #list, pos, -1 do
                list[i + 1] = list[i]
            end
            list[pos] = value
        end
    end
end
if table.remove == nil then
    function table.remove(list, pos)
        local len = #list
        pos = pos or len
        local val = list[pos]
        for i = pos, len - 1 do
            list[i] = list[i + 1]
        end
        list[len] = nil
        return val
    end
end

-- Disable coroutine and file/system globals for strict sandbox parity.
-- `false`, not `nil`: assigning nil leaves dead keys in piccolo 0.3's global table, which panics
-- ("all keys must be live when table is grown") once the table grows after a GC cycle.
coroutine = false
io = false
os = false
debug = false
loadfile = false
dofile = false
package = false
"#;

/// Sandboxed Lua execution environment bound to a set of gunpack scripts.
pub struct LuaSandbox {
    lua: Lua,
    fuel_budget: i32,
}

impl LuaSandbox {
    /// Creates a new sandboxed Lua VM with access only to `scripts` via custom `require`.
    pub fn new(scripts: BTreeMap<ResourceId, String>) -> Result<Self, GunPackError> {
        Self::new_shared(Arc::new(scripts))
    }

    /// Creates a new sandboxed Lua VM sharing an existing immutable script map (`Arc`).
    pub fn new_shared(scripts: Arc<BTreeMap<ResourceId, String>>) -> Result<Self, GunPackError> {
        let mut lua = Lua::full();

        // Install bit32 shim, TaCZ constants, and strip coroutine/system globals.
        let init_exec = lua
            .try_enter(|ctx| {
                let closure = Closure::load(ctx, None, BIT32_SHIM.as_bytes())?;
                Ok(ctx.stash(Executor::start(ctx, closure.into(), ())))
            })
            .map_err(|e| GunPackError::LuaError(format!("init load failed: {e}")))?;
        run_with_fuel(&mut lua, &init_exec, DEFAULT_FUEL_BUDGET)?;

        // Install sandboxed `require(name)` backed solely by `scripts` and `_TACZ_LOADED`.
        lua.try_enter(|ctx| {
            let loaded_table = Table::new(&ctx);
            ctx.set_global("_TACZ_LOADED", loaded_table)?;

            let scripts_ref = Arc::clone(&scripts);
            let loader_cb = Callback::from_fn(&ctx, move |ctx, _fuel, mut stack| {
                let raw_name: piccolo::String<'_> = stack.consume(ctx)?;
                let name = raw_name
                    .to_str()
                    .map_err(|e| piccolo::Error::from_value(Value::String(piccolo::String::from_slice(&ctx, e.to_string().as_bytes()))))?;
                let id = ResourceId::parse_with_default(name, TACZ_NAMESPACE).map_err(|e| {
                    piccolo::Error::from_value(Value::String(piccolo::String::from_slice(
                        &ctx,
                        e.to_string().as_bytes(),
                    )))
                })?;
                let Some(source) = scripts_ref.get(&id) else {
                    let msg = format!("module '{id}' not found in gunpack scripts");
                    return Err(piccolo::Error::from_value(Value::String(
                        piccolo::String::from_slice(&ctx, msg.as_bytes()),
                    )));
                };
                let chunk_name = format!("@{id}");
                let closure = Closure::load_with_env(
                    ctx,
                    Some(&chunk_name),
                    source.as_bytes(),
                    ctx.globals(),
                )?;
                stack.push_back(Value::Function(closure.into()));
                Ok(piccolo::CallbackReturn::Return)
            });

            ctx.set_global("_tacz_load_module", loader_cb)?;
            Ok(())
        })
        .map_err(|e| GunPackError::LuaError(format!("failed to register require loader: {e}")))?;

        let require_setup = r#"
function require(name)
    local cached = _TACZ_LOADED[name]
    if cached ~= nil then
        return cached
    end
    local chunk = _tacz_load_module(name)
    local result = chunk()
    if result == nil then
        result = true
    end
    _TACZ_LOADED[name] = result
    return result
end
"#;
        let req_exec = lua
            .try_enter(|ctx| {
                let closure = Closure::load(ctx, Some("@require_bootstrap"), require_setup.as_bytes())?;
                Ok(ctx.stash(Executor::start(ctx, closure.into(), ())))
            })
            .map_err(|e| GunPackError::LuaError(format!("require bootstrap failed: {e}")))?;
        run_with_fuel(&mut lua, &req_exec, DEFAULT_FUEL_BUDGET)?;

        Ok(Self {
            lua,
            fuel_budget: DEFAULT_FUEL_BUDGET,
        })
    }

    /// The underlying VM, for hosts that drive their own scripts (animation state machines).
    pub(crate) fn lua_mut(&mut self) -> &mut Lua {
        &mut self.lua
    }

    /// Evaluates an inline attachment modifier function `(val, base) -> y`.
    ///
    /// Supports both TaCZ's `x, r -> y` assignment convention (e.g. `"if (x > 10) then y = 10 else y = x end"`)
    /// and explicit `return` statements using either `(x, r)` or `(val, base)`.
    pub fn eval_modifier(&mut self, script: &str, val: f64, base: f64) -> Result<f64, GunPackError> {
        let wrapped = format!(
            "local x, r = ..., select(2, ...)\n\
             local val, base = x, r\n\
             local y = x\n\
             local __res = (function()\n{script}\nend)()\n\
             if __res ~= nil then return __res end\n\
             return y"
        );
        let exec = self
            .lua
            .try_enter(|ctx| {
                let closure = Closure::load(ctx, Some("@modifier"), wrapped.as_bytes())?;
                Ok(ctx.stash(Executor::start(ctx, closure.into(), (val, base))))
            })
            .map_err(|e| GunPackError::LuaError(format!("modifier compile error: {e}")))?;

        run_with_fuel(&mut self.lua, &exec, self.fuel_budget)?;

        self.lua
            .try_enter(|ctx| {
                let result: Value<'_> = ctx.fetch(&exec).take_result::<Value<'_>>(ctx)??;
                match result.to_number() {
                    Some(n) => Ok(n),
                    None => Err(piccolo::Error::from_value(Value::String(
                        piccolo::String::from_slice(&ctx, b"modifier did not return a number"),
                    ))),
                }
            })
            .map_err(|e| GunPackError::LuaError(format!("modifier runtime error: {e}")))
    }

    /// Executes an arbitrary Lua snippet in the sandbox and returns a numeric result.
    pub fn eval_number(&mut self, chunk_name: &str, code: &str) -> Result<f64, GunPackError> {
        let exec = self
            .lua
            .try_enter(|ctx| {
                let closure = Closure::load(ctx, Some(chunk_name), code.as_bytes())?;
                Ok(ctx.stash(Executor::start(ctx, closure.into(), ())))
            })
            .map_err(|e| GunPackError::LuaError(format!("compile error in {chunk_name}: {e}")))?;

        run_with_fuel(&mut self.lua, &exec, self.fuel_budget)?;

        self.lua
            .try_enter(|ctx| {
                let result: Value<'_> = ctx.fetch(&exec).take_result::<Value<'_>>(ctx)??;
                match result.to_number() {
                    Some(n) => Ok(n),
                    None => Err(piccolo::Error::from_value(Value::String(
                        piccolo::String::from_slice(&ctx, b"chunk did not return a number"),
                    ))),
                }
            })
            .map_err(|e| GunPackError::LuaError(format!("runtime error in {chunk_name}: {e}")))
    }
}

pub(crate) fn run_with_fuel(
    lua: &mut Lua,
    exec: &StashedExecutor,
    budget: i32,
) -> Result<(), GunPackError> {
    let mut fuel = Fuel::with(budget);
    lua.try_enter(|ctx| {
        let e = ctx.fetch(exec);
        if !e.step(ctx, &mut fuel) {
            return Err(piccolo::Error::from_value(Value::String(
                piccolo::String::from_slice(&ctx, b"Lua execution exceeded fuel budget"),
            )));
        }
        Ok(())
    })
    .map_err(|e| GunPackError::LuaError(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sandbox_blocks_io_os_loadfile_and_allows_safe_stdlibs() {
        let mut vm = LuaSandbox::new(BTreeMap::new()).unwrap();

        // Forbidden globals must be nil.
        let blocked = vm
            .eval_number(
                "@isolation_check",
                r#"
                if io or os or loadfile or dofile or debug or coroutine then
                    return 0
                end
                return 1
                "#,
            )
            .unwrap();
        assert_eq!(blocked, 1.0);

        // Attempting to call io.open / os.execute / loadfile must fail.
        assert!(vm.eval_number("@io_fail", "return io.open('x')").is_err());
        assert!(vm.eval_number("@os_fail", "return os.execute('echo hi')").is_err());
        assert!(vm.eval_number("@loadfile_fail", "return loadfile('x')").is_err());

        // Safe stdlibs (math, string, table, bit32) must work.
        let safe = vm
            .eval_number(
                "@safe_libs",
                r#"
                local t = { 10, 20 }
                table.insert(t, 30)
                local mask = bit32.band(bit32.lshift(1, 3), 0xFF)
                return math.floor(math.sqrt(16)) + #string.sub("tacz", 1, 2) + t[3] + mask
                "#,
            )
            .unwrap();
        assert_eq!(safe, 4.0 + 2.0 + 30.0 + 8.0);
    }

    #[test]
    fn custom_require_loads_gunpack_scripts_and_evaluates_modifiers() {
        let mut scripts = BTreeMap::new();
        scripts.insert(
            ResourceId::parse("tacz:helper_math").unwrap(),
            r#"
            local M = {}
            function M.double(n) return n * 2 end
            return M
            "#
            .to_owned(),
        );
        scripts.insert(
            ResourceId::parse("tacz:db_short_gun_logic").unwrap(),
            r#"
            local M = {}
            function M.shoot(api)
                if (api:getFireMode() == BURST) then
                    api:shootOnce(true)
                    api:shootOnce(true)
                else
                    api:shootOnce(true)
                end
            end
            return M
            "#
            .to_owned(),
        );

        let mut vm = LuaSandbox::new(scripts).unwrap();

        let from_require = vm
            .eval_number(
                "@req_test",
                r#"
                local h = require("tacz:helper_math")
                return h.double(21)
                "#,
            )
            .unwrap();
        assert_eq!(from_require, 42.0);

        // Call TaCZ gun script with a mock API table.
        let shots = vm
            .eval_number(
                "@gun_script_test",
                r#"
                local logic = require("tacz:db_short_gun_logic")
                local count = 0
                local api = {
                    getFireMode = function(self) return BURST end,
                    shootOnce = function(self, consume) count = count + 1 end,
                }
                logic.shoot(api)
                return count
                "#,
            )
            .unwrap();
        assert_eq!(shots, 2.0);

        // Inline modifier: TaCZ (x, r) -> y style and (val, base) return style.
        let clamped = vm
            .eval_modifier("if (x > 10) then y = 10 else y = x end", 15.0, 8.0)
            .unwrap();
        assert_eq!(clamped, 10.0);

        let scaled = vm
            .eval_modifier("return val * 0.5 + base", 20.0, 4.0)
            .unwrap();
        assert_eq!(scaled, 14.0);
    }
}
