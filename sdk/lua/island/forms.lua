-- 声明保存在插件 VM；每次挂载独立创建动作和编辑状态。跨线程仍只传 island.prefs 快照。
local p = island.prefs
local data = require "island.forms.data"
local rules = require "island.forms.rules"
local f = {}

local function copy(t)
  if type(t) ~= "table" then return t end
  local out = {}
  for k, v in pairs(t) do out[k] = copy(v) end
  -- 实体换序后不能再用原下标猜空数组与空表的类型。
  local mt = getmetatable(t)
  if not next(out) and type(mt) == "table" and mt.__island_array ~= nil then setmetatable(out, mt) end
  return out
end

local function identifier(s)
  assert(type(s) == "string" and s:match("^[%w_%-]+$"), "invalid form key")
  return s
end

local function matches(condition, values, fallback)
  if condition == nil then return fallback end
  if type(condition) == "function" then return not not condition(values) end
  for key, wanted in pairs(condition) do
    if values[key] ~= wanted then return false end
  end
  return true
end

---@alias IslandFieldCondition table<string,any>|fun(values: table):boolean
---@class IslandFieldOptions: IslandPrefsTextStyle
---@field default? any
---@field required? boolean
---@field visible_when? IslandFieldCondition
---@field disabled_when? IslandFieldCondition
---@field validate? fun(value:any, values:table):string?
---@field placeholder? string
---@field options? {value:string|integer,label:string}[]
---@field source? fun(values:table,done:fun(options:table[]?)):table[]|fun()
---@field depends_on? string[]
---@field searchable? boolean
---@field min? number
---@field max? number
---@field step? number
---@field unit? string
---@field presets? string[]
---@field directory? boolean|fun(values:table):boolean # 仅 file_picker：选择文件夹
---@class IslandField: IslandFieldOptions
---@field key string
---@field kind string
---@field label string
---@param kind string
---@return fun(key:string, label:string, opts?:IslandFieldOptions):IslandField
local function field(kind)
  return function(key, label, opts)
    local spec = copy(opts or {})
    spec.kind, spec.key, spec.label = kind, identifier(key), label
    return spec
  end
end

f.text = field("text")
f.toggle = field("toggle")
f.number = field("number")
f.slider = field("slider")
f.range_pair = field("range_pair")
f.select = field("select")
f.search_select = field("search_select")
f.multiselect = field("multiselect")
f.tags = field("tags")
f.color = field("color")
---仅用于草稿。配置中保存凭据槽名，显式清除后为 false，以覆盖 Header 的默认槽。
f.secret = field("secret")
f.textarea = field("textarea")
f.time_picker = field("time_picker")
f.file_picker = field("file_picker")

---@param spec {id:string,title:string,start:(fun(show:fun(challenge:{message?:string,qr?:string,url?:string}),finish:fun(result:any)):fun()),on_success:fun(result:any,ctx:IslandPrefsContext)}
---@return IslandFormChild
function f.authorization(spec)
  identifier(spec.id)
  assert(spec.start and spec.on_success, "authorization requires start and on_success")
  return data.authorization(spec)
end

-- 命名动作使失焦和紧随其后的保存可以跨重建投递，名字不得在两个编辑对象间复用。
local function route(ui, id, fn)
  assert(not ui.actions[id], "duplicate form action: " .. id)
  local draft = ui.draft
  -- 保存或取消已生效，但列表重建可能失败。旧页只能重试展示，不能再读凭据或执行草稿动作。
  ui.actions[id] = draft and function(...)
    if ui.draft ~= draft then return ui.ctx.session:set {} end
    return fn(...)
  end or fn
  return id
end

local function defaults(fields, values)
  local seen = {}
  for _, spec in ipairs(fields) do
    local key = spec.key
    assert(not seen[key], "duplicate field: " .. key)
    if spec.source then
      assert(spec.kind == "select" or spec.kind == "search_select" or spec.kind == "multiselect",
        "source requires a choice field")
      for _, dep in ipairs(spec.depends_on or {}) do assert(seen[dep], "dependency must precede field: " .. dep) end
    end
    seen[key] = true
    if spec.source and spec.kind ~= "multiselect" and values[key] == false then
      -- 单选显式清空的存储值，回填时不再套用默认选项。
      values[key] = nil
    elseif values[key] == nil and spec.kind ~= "secret" then
      local v = spec.default
      if v == nil then
        if spec.kind == "toggle" then v = false
        elseif spec.kind == "number" or spec.kind == "slider" then v = spec.min or 0
        elseif spec.kind == "range_pair" then v = {low = spec.min or 0, high = spec.max or spec.min or 0}
        elseif spec.kind == "select" or spec.kind == "search_select" then
          if not spec.source then v = spec.options and spec.options[1] and spec.options[1].value end
        elseif spec.kind == "tags" or spec.kind == "multiselect" then v = {}
        elseif spec.kind == "time_picker" then v = "00:00"
        elseif spec.kind == "color" then v = "#000000"
        else v = "" end
      end
      values[key] = copy(v)
    end
  end
end

local function present(draft, spec)
  local value = draft.values[spec.key]
  if spec.kind == "secret" then
    local pending = draft.secrets[spec.key]
    if pending ~= nil then return pending ~= false end
    return not not value and draft.ctx.secrets.has(value)
  end
  if type(value) == "string" then return value:find("%S") ~= nil end
  if type(value) == "table" then return next(value) ~= nil end
  return value ~= nil
end

local function inputs(ui, model, change)
  local children = {}
  local steps = model.editor and model.editor.steps
  for _, spec in ipairs(steps and steps[model.step].fields or model.fields) do
    local visible = matches(spec.visible_when, model.values, true)
    assert(not spec.source or model.sources, "use a draft for dependent data sources")
    local source = spec.source and model.sources[spec.key]
    if visible and spec.source and not (source and source.rows and #source.rows > 0) then
      children[#children + 1] = data.notice(ui, model, spec)
    elseif visible and spec.kind == "conditions" then
      children[#children + 1] = rules.controls(model, spec, function(suffix, fn)
        return route(ui, model.id .. ":term:" .. suffix, fn)
      end, change)
      local problem = model.errors and model.errors[spec.key]
      if problem then children[#children + 1] = p.error(data.styled(spec, { title = problem })) end
    elseif visible then
      local key = spec.key
      -- 能力类型或选项批次变更后，即使键和值相同，也不能转投旧控件的输入。
      local id = model.id .. ":" .. spec.kind .. ":" .. key .. (source and ":" .. source.serial or "")
      local input = {
        id = id, label = spec.label, placeholder = spec.placeholder,
        disabled = matches(spec.disabled_when, model.values, false),
        on_change = route(ui, id, function(value) change(spec, value) end),
      }
      local problem = model.errors and model.errors[key]
      if spec.kind == "secret" then
        assert(model.secrets, "use a draft for credential inputs")
        input.has_value = present(model, spec)
        input.on_clear = route(ui, id .. ":clear", function() change(spec, false) end)
      else
        input.value, input.options = model.values[key], source and source.rows or spec.options
        input.searchable = spec.searchable
        input.min, input.max, input.step, input.unit = spec.min, spec.max, spec.step, spec.unit
        input.presets = spec.presets
        if spec.kind == "text" then input.validation_error = problem end
        if spec.kind == "file_picker" then
          local directory = spec.directory
          if type(directory) == "function" then directory = directory(model.values) end
          input.directory = not not directory
        end
      end
      local kind = source and spec.kind == "select" and "search_select" or spec.kind
      if kind == "range_pair" then
        input.low, input.high = input.value.low, input.value.high
        children[#children + 1] = p.row(data.styled(spec, { id = id, title = spec.label, trailing = p.range_pair(input) }))
      else
        children[#children + 1] = p[kind](data.styled(spec, input))
      end
      if source and source.removed then
        children[#children + 1] = p.callout(data.styled(spec, { title = "原选项已失效，请检查" .. spec.label, tone = "warning" }))
      end
      if problem and spec.kind ~= "text" then
        children[#children + 1] = p.callout(data.styled(spec, { title = problem, tone = "destructive" }))
      end
    end
  end
  return children
end

local function field_error(d, spec)
  local source = spec.source and d.sources[spec.key]
  if source and not source.rows then return "请等待加载完成或重试" end
  if spec.required and (spec.source and not source or not present(d, spec)) then
    return "请填写" .. spec.label
  end
  if spec.validate then return spec.validate(d.values[spec.key], d.values) end
end

local function validate(d, fields)
  d.errors, d.problem = {}, nil
  for _, spec in ipairs(fields) do
    if matches(spec.visible_when, d.values, true) and not matches(spec.disabled_when, d.values, false) then
      d.errors[spec.key] = field_error(d, spec)
    end
  end
  if not next(d.errors) and d.editor.validate and fields == d.fields then
    local result = d.editor.validate(copy(d.values))
    if type(result) == "table" then d.errors = result else d.problem = result end
  end
  if next(d.errors) or d.problem then
    if d.editor.steps and fields == d.fields then
      for i = #d.editor.steps, 1, -1 do
        for _, spec in ipairs(d.editor.steps[i].fields) do
          if d.errors[spec.key] then d.step = i; break end
        end
      end
    end
    d.problem = d.problem or "请检查标出的字段"
    d.ctx.session:set {}
    return false
  end
  return true
end

local function cancel_test(d)
  local task = d.task
  d.task = nil
  if task and task.cancel then pcall(task.cancel) end
end

local function test(ui, d)
  if d.task or not validate(d, d.fields) then return end
  local task = {}
  d.task, d.result = task, nil
  -- 只在本次测试期间允许取用草稿中的密钥。异常与响应正文都不能进入页面或日志。
  local function secret(key)
    if ui.draft ~= d or d.task ~= task or not d.ctx.session:is_open() then return end
    for _, spec in ipairs(d.fields) do
      if spec.kind == "secret" and spec.key == key then
        local value = d.secrets[key]
        if value ~= nil then return value or nil end
        if d.values[key] then return d.ctx.secrets.get(d.values[key]) end
      end
    end
  end
  local function done(success)
    if ui.draft ~= d or d.task ~= task or not d.ctx.session:is_open() then return end
    d.task, d.result = nil, success == true
    d.ctx.session:set {}
  end
  local ok, result = pcall(d.editor.test, copy(d.values), secret, done)
  if ok and type(result) == "function" then
    if d.task == task then
      task.cancel = result
      d.ctx.session:set {}
    end
  else done(ok and result) end
end

local function clear(ui)
  local d = ui.draft
  ui.draft = nil
  if d then
    d.secrets = {}
    cancel_test(d)
    data.close(d.sources)
  end
end

local function edit(ui, editor, current, save)
  if ui.draft then return end
  local values = copy(current)
  defaults(editor.fields, values)
  ui.serial = ui.serial + 1
  ui.draft = {
    id = "draft:" .. ui.serial, ctx = ui.ctx, editor = editor, fields = editor.fields,
    values = values, secrets = {}, step = 1, save = save, sources = {}, serial = 0, copy = copy, visible = matches,
  }
  local ok, err = pcall(function()
    data.resolve(ui.draft)
    ui.ctx.session:set {}
  end)
  if not ok then clear(ui); error(err, 0) end
  data.close(ui.auth)
end

local function submit(ui, d)
  if d.task or not validate(d, d.fields) then return end
  local values, secrets = copy(d.values), {}
  -- 新实体没有旧 TOML 类型可参考，空的标签和多选也必须写成 []。
  for _, field in ipairs(d.fields) do
    if (field.kind == "tags" or field.kind == "multiselect") and not next(values[field.key]) then
      setmetatable(values[field.key], { __island_array = true })
    elseif field.source and values[field.key] == nil then
      -- custom 表递归继承 Header；省略键会复活失效的默认 ID。false 不与字符串或整数选项冲突。
      values[field.key] = false
    end
  end
  -- 只保存槽引用；未改、清除、替换是三个不同意图，失败时不丢失重试所需的草稿。
  for key, pending in pairs(d.secrets) do
    local slot = d.values[key]
    if pending ~= false then
      slot = slot or ("forms." .. ui.ctx.new_id())
      values[key] = slot
    else
      -- 显式覆盖 Header 中可能存在的默认槽；再次编辑、保存也不能恢复这个引用。
      values[key] = false
    end
    if slot then secrets[slot] = pending end
  end
  d.save(values, secrets)
  clear(ui)
  ui.ctx.session:set {}
end

local function draft_view(ui, d)
  local editor = d.editor
  local labels = editor.test_labels or { "测试连接", "连接成功", "连接失败，请检查配置" }
  local steps = editor.steps
  local step = steps and steps[d.step]
  local nodes = inputs(ui, d, function(spec, value)
    data.update(d, function()
      d.errors, d.problem, d.result, d.task = nil, nil, nil, nil
      if spec.kind == "secret" then d.secrets[spec.key] = value
      else d.values[spec.key] = value end
      local source = d.sources[spec.key]
      if source and source.removed then
        d.sources[spec.key] = { serial = source.serial, rows = source.rows, finished = true }
      end
      data.resolve(d, spec.key)
    end)
  end)
  if step then
    table.insert(nodes, 1, p.badge { text = ("%d / %d · %s"):format(d.step, #steps, step.title), tone = "accent" })
  end
  if d.problem then
    nodes[#nodes + 1] = p.callout { title = d.problem, tone = "destructive" }
  elseif d.result ~= nil then
    nodes[#nodes + 1] = p.callout { title = d.result and labels[2] or labels[3],
      tone = d.result and "positive" or "destructive" }
  end
  local function action(key, label, fn, primary, loading)
    return p.action { label = label, style = primary and "primary" or "secondary",
      disabled = d.task ~= nil, loading = loading, on_click = route(ui, d.id .. ":" .. key, fn) }
  end
  local buttons = {}
  if d.step > 1 then
    buttons[#buttons + 1] = action("prev:" .. d.step, "上一步", function()
      data.update(d, function() d.step, d.problem, d.errors = d.step - 1, nil, nil end)
    end)
  end
  if steps and d.step < #steps then
    -- 步号属于动作身份，双击不能跳过中间步骤。
    buttons[#buttons + 1] = action("next:" .. d.step, "下一步", function()
      if validate(d, step.fields) then
        data.update(d, function() d.step = d.step + 1 end)
      end
    end, true)
  else
    if editor.test then
      buttons[#buttons + 1] = action("test", labels[1], function() test(ui, d) end, false, d.task ~= nil)
    end
    buttons[#buttons + 1] = action("save", "保存", function() submit(ui, d) end, true)
  end
  return p.subview { title = editor.title, children = nodes, footer_actions = buttons,
    on_close = route(ui, d.id .. ":cancel", function() clear(ui); d.ctx.session:set {} end) }
end

---@class IslandFormSpec
---@field title string
---@field key? string # 独立表单绑定 Header custom 表；实体编辑器由集合指定键。
---@field fields IslandField[]
---@field validate? fun(values:table):string|table<string,string>|nil
---@field test? fun(values:table, secret:fun(key:string):string?, done:fun(ok:boolean)):boolean|fun()
---@param spec IslandFormSpec
---@return IslandFormSpec
function f.form(spec)
  assert(type(spec.fields) == "table" and spec.title, "form requires fields and title")
  return spec
end

---@param spec {title:string,key?:string,steps:{title:string,fields:IslandField[]}[],validate?:function,test?:function}
---@return IslandFormSpec
function f.wizard(spec)
  assert(#spec.steps > 0, "wizard requires steps")
  local editor = copy(spec)
  editor.fields = {}
  for _, step in ipairs(editor.steps) do
    for _, field in ipairs(step.fields) do editor.fields[#editor.fields + 1] = field end
  end
  return editor
end

local function single(ui, editor)
  local key = identifier(editor.key)
  return p.action { label = editor.title, on_click = route(ui, "edit:" .. key, function()
    edit(ui, editor, ui.ctx.settings[key], function(values, secrets)
      ui.ctx.config.commit { settings = { [key] = values }, secrets = secrets }
    end)
  end) }
end

-- custom 也可能由外部编辑；绝不能把带洞、非数组或重复 ID 误当空列表覆盖。
local function index_by_id(items)
  local by_id, count = {}, 0
  for i, item in pairs(items) do
    assert(type(i) == "number" and i >= 1 and i % 1 == 0 and type(item) == "table", "invalid entity array")
    assert(type(item.id) == "string" and item.id:find("%S") and not by_id[item.id], "invalid entity id")
    by_id[item.id], count = i, count + 1
  end
  for i = 1, count do assert(items[i], "sparse entity array") end
  return by_id
end

---@class IslandEntitySpec
---@field key string
---@field title string
---@field editor IslandFormSpec
---@field item fun(values:table):IslandPrefsEntitySummary
---@field searchable? boolean
---@field reorderable? boolean
---@field toggleable? boolean
---@field batch? boolean # 对当前筛选结果统一启用或停用
---@field add_label? string
---@field add_style? IslandPrefsActionStyle # 默认 primary。
---@param spec IslandEntitySpec
---@return IslandFormChild
function f.entities(spec)
  local key, editor = identifier(spec.key), spec.editor
  local scope = "entities:" .. key
  return function(ctx, ui)
    local source = ctx.settings[key]
    local by_id = index_by_id(source)
    -- 本页动作共享一份列表快照。提交成功即失效，后续重建失败也不能用旧数组覆盖已写入的结果。
    local committed = false
    local function check_current()
      if committed then
        ctx.session:set {}
        error("列表已更新，请重新确认", 0)
      end
    end
    local function commit(items, secrets, remove)
      check_current()
      ctx.config.commit { settings = { [key] = items }, secrets = secrets, remove = remove }
      committed = true
    end
    local function open(index)
      check_current()
      local item = index and source[index] or { id = ctx.new_id(), enabled = spec.toggleable and true or nil }
      edit(ui, editor, item, function(values, secrets)
        assert(values.id == item.id, "entity id is immutable")
        local items = copy(source)
        items[index or #items + 1] = values
        commit(items, secrets)
        ui.search[key] = nil
      end)
    end
    local add = p.action { label = spec.add_label or "添加", style = spec.add_style or "primary",
      on_click = route(ui, scope .. ":add", function() open() end) }
    local children, items, filtered = {}, {}, {}
    local query = ui.search[key] or ""
    if spec.searchable and (#source > 0 or query ~= "") then
      children[1] = p.text { label = "搜索", value = query, on_change = route(ui, scope .. ":search", function(q)
        ui.search[key] = q
        ctx.session:set {}
      end) }
    end
    for i, item in ipairs(source) do
      local row = spec.item(copy(item))
      if row.visible ~= false and (row.title .. " " .. (row.subtitle or "")):lower():find(query:lower(), 1, true) then
        if not row.disabled then filtered[#filtered + 1] = i end
        row.id = item.id
        row.on_edit = function() open(i) end
        row.on_delete = function()
          local slots, next_items = {}, copy(source)
          for _, field in ipairs(editor.fields) do
            if field.kind == "secret" and item[field.key] then slots[#slots + 1] = item[field.key] end
          end
          table.remove(next_items, i)
          commit(next_items, nil, { title = row.title, slots = slots })
          ctx.session:set {}
        end
        if spec.toggleable or row.enabled ~= nil then
          row.enabled = item.enabled ~= false
          row.on_toggle = function(value)
            local next_items = copy(source)
            next_items[i].enabled = value
            commit(next_items)
            ctx.session:set {}
          end
        end
        items[#items + 1] = p.entity_item(row)
      end
    end
    -- 筛选时只展示部分实体，禁止把子序列当作整个集合的顺序写回。
    local reorder = spec.reorderable and query == "" and #source > 1 and #filtered == #source
    children[#children + 1] = p.collection { items = items, reorderable = reorder,
      empty = p.empty { icon = "+", title = query == "" and "暂无项目" or "没有匹配项", description = spec.title },
      on_reorder = reorder and function(ids)
        local next_items, seen = {}, {}
        assert(#ids == #source, "invalid reorder length")
        for i, id in ipairs(ids) do
          assert(by_id[id] and not seen[id], "invalid reorder id")
          next_items[i], seen[id] = source[by_id[id]], true
        end
        commit(next_items)
        ctx.session:set {}
      end or nil }
    local actions = { add }
    if spec.toggleable and spec.batch and #filtered > 1 then
      for _, enabled in ipairs({true, false}) do
        local label = (enabled and "启用" or "停用") .. "筛选结果（" .. #filtered .. "）"
        actions[#actions + 1] = p.action { label = label, on_click = function()
          local updated = copy(source)
          for _, i in ipairs(filtered) do updated[i].enabled = enabled end
          commit(updated)
          ctx.session:set {}
        end }
      end
    end
    return p.section { id = scope, title = spec.title, actions = actions, children = children }
  end
end

---@param spec {key:string,title:string,fields:{value:string,label:string}[],sample?:fun():table}
---@return IslandFormChild
function f.rules(spec) return rules.spec(f, spec) end

---@param items table[]
---@param record table
---@return "include"|"exclude"|nil, string?
function f.evaluate(items, record) return rules.evaluate(items, record) end

---@alias IslandFormChild IslandPrefsNode|fun(ctx:IslandPrefsContext):IslandPrefsNode?

-- 即时控件没有保存阶段；旧命名动作可能遇到已收窄的设备能力，须先按最新声明验证。
local function bound(ui, id, fields, current, apply)
  local values = copy(current)
  defaults(fields, values)
  local model = { id = id, fields = fields, values = values }
  return inputs(ui, model, function(field, value)
    local kind, key = field.kind, field.key
    if kind == "select" or kind == "search_select" or kind == "multiselect" then
      local allowed = {}
      for _, option in ipairs(field.options) do allowed[option.value] = true end
      for _, v in ipairs(kind == "multiselect" and value or {value}) do
        assert(allowed[v], "选项已更新，请重新选择")
        allowed[v] = nil
      end
    elseif kind == "number" or kind == "slider" or kind == "range_pair" then
      local low, high = value, value
      if kind == "range_pair" then low, high = value.low, value.high end
      assert(low <= high and (not field.min or low >= field.min) and (not field.max or high <= field.max),
        "数值超出可选范围")
    end
    local proposed = copy(values)
    proposed[key] = value
    local problem = field_error({values = proposed}, field)
    if problem then error(problem, 0) end
    apply(key, value, ui.ctx)
    ui.ctx.session:set {}
  end)
end

---@param spec {id:string, fields:IslandField[], values:(fun(ctx:IslandPrefsContext):table), on_change:fun(key:string, value:any, ctx:IslandPrefsContext)}
---@return IslandFormChild
function f.bind(spec)
  local id = "bind:" .. identifier(spec.id)
  return function(ctx, ui)
    local nodes = bound(ui, id, spec.fields, spec.values(ctx), spec.on_change)
    return p.stack { id = id, children = nodes }
  end
end

---@class IslandTreeItem: IslandPrefsTextStyle
---@field id string
---@field title string
---@field children? IslandTreeItem[]
---@field disabled? boolean
---@field values? table
---@field capabilities? IslandField[]

local function tree(spec, leaf)
  local scope = "tree:" .. identifier(spec.id)
  return function(ctx, ui)
    local seen = {}
    local function branch(items)
      local nodes = {}
      for i, item in ipairs(items) do
        local id = identifier(item.id)
        -- 设备可跨分组移动，动作始终跟随设备而非当前位置或房间名称。
        assert(not seen[id], "duplicate tree item: " .. id)
        seen[id] = true
        if item.children then
          nodes[i] = p.tree(data.styled(item, { id = id, title = item.title, disabled = item.disabled,
            children = branch(item.children) }))
        else
          nodes[i] = p.card(data.styled(item, { id = id, title = item.title, disabled = item.disabled,
            children = leaf(item, ctx, ui, scope .. ":" .. id) }))
        end
      end
      return nodes
    end
    return p.stack { id = scope, children = branch(spec.items(ctx)) }
  end
end

---@param spec {id:string, items:(fun(ctx:IslandPrefsContext):IslandTreeItem[]), render:fun(item:IslandTreeItem,ctx:IslandPrefsContext):IslandPrefsNode[]}
---@return IslandFormChild
function f.tree(spec)
  return tree(spec, function(item, ctx) return spec.render(item, ctx) end)
end

---@param spec {id:string,items:(fun(ctx:IslandPrefsContext):IslandTreeItem[]),on_change:fun(id:string,key:string,value:any,ctx:IslandPrefsContext)}
---@return IslandFormChild
function f.devices(spec)
  return tree(spec, function(item, ctx, ui, scope)
    local nodes = bound(ui, scope, item.capabilities, item.values, function(key, value)
      spec.on_change(item.id, key, value, ctx)
    end)
    if item.disabled then
      table.insert(nodes, 1, p.status { text = "离线", tone = "warning" })
    end
    return nodes
  end)
end

local function children(ui, list)
  local nodes = {}
  for _, child in ipairs(list) do
    local node = child
    if type(child) == "function" then node = child(ui.ctx, ui)
    elseif type(child) == "table" then node = single(ui, child) end
    nodes[#nodes + 1] = node
  end
  return nodes
end

-- 布局只解析直接子项，组件声明可被不同挂载实例复用。
---@param container fun(spec:table):IslandPrefsNode
---@param spec table
---@return IslandFormChild
function f.compose(container, spec)
  return function(_, ui)
    local opts = {}
    for k, v in pairs(spec) do opts[k] = v end
    opts.children = children(ui, spec.children)
    return container(opts)
  end
end

---@class IslandFormTab
---@field id string
---@field title string
---@field children (IslandFormChild|IslandFormSpec)[]
---@field actions? IslandPrefsAction[]
---@param spec {tabs:IslandFormTab[], close?:fun(ctx:IslandPrefsContext)}
---@return fun(ctx:IslandPrefsContext):IslandPrefsMount
function f.page(spec)
  return function(ctx)
    local ui = { ctx = ctx, actions = {}, search = {}, serial = 0, auth = {} }
    local function view()
      -- 快照独占已解析的回调。清空注册表可释放已离开的实体、查询和草稿。
      for key in pairs(ui.actions) do ui.actions[key] = nil end
      local tabs = {}
      for i, tab in ipairs(spec.tabs) do
        local nodes = not ui.draft and children(ui, tab.children) or {}
        tabs[i] = { id = tab.id, title = tab.title, children = nodes }
        if not ui.draft then tabs[i].actions = tab.actions end
      end
      return p.page { tabs = tabs, subview = ui.draft and draft_view(ui, ui.draft) }
    end
    return { actions = ui.actions, view = view, close = function()
      clear(ui)
      data.close(ui.auth)
      if spec.close then spec.close(ctx) end
    end }
  end
end

return f
