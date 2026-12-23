-- 数据源只在挂载后的动作或回执里执行，view 只能消费已经解析的结果。
local p = island.prefs
local data = {}

local function stop(tasks, key)
  local task = tasks[key]
  tasks[key] = nil
  -- 先撤销身份：取消函数可以同步触发完成回调。
  if task and task.cancel then pcall(task.cancel) end
end

function data.close(tasks, keep)
  for key, task in pairs(tasks) do
    if not keep or keep[key] ~= task then stop(tasks, key) end
  end
end

local function shallow(t)
  local out = {}
  for k, v in pairs(t) do out[k] = v end
  return out
end

-- session:set 只有在 Lua 视图和宿主解码均成功后才生效。草稿同步提交；
-- 任务只复制引用，成功才取消旧请求，失败只撤销本次新开的请求。
function data.update(d, change)
  local before = shallow(d)
  d.values, d.secrets, d.sources = shallow(d.values), shallow(d.secrets), shallow(d.sources)
  local ok, err = pcall(function()
    change()
    d.ctx.session:set {}
  end)
  if not ok then
    local rejected = d.sources
    for k in pairs(d) do d[k] = before[k] end
    for k, v in pairs(before) do d[k] = v end
    data.close(rejected, d.sources)
    error(err, 0)
  end
  data.close(before.sources, d.sources)
  if before.task and before.task ~= d.task and before.task.cancel then pcall(before.task.cancel) end
end

local function options(rows)
  if type(rows) ~= "table" then return end
  local seen, count = {}, 0
  for i, item in pairs(rows) do
    if type(i) ~= "number" or i < 1 or i % 1 ~= 0 or type(item) ~= "table"
      or type(item.label) ~= "string" or not item.label:find("%S") then return end
    local v = item.value
    if type(v) ~= "string" and not (type(v) == "number" and math.abs(v) < 2^53 and v % 1 == 0)
      or seen[v] then return end
    seen[v], count = true, count + 1
  end
  for i = 1, count do if not rows[i] then return end end
  return seen
end

local function availability(d, spec, blocked)
  local state = "ready"
  for _, key in ipairs(spec.depends_on or {}) do
    local parent, value = d.sources[key], d.values[key]
    if blocked[key] == "missing" then return "missing" end
    if blocked[key] or parent and not parent.rows then
      state = "pending"
    elseif value == nil or value == "" or type(value) == "table" and not next(value) then
      return "missing"
    end
  end
  return state
end

local function load(d, spec)
  d.serial = d.serial + 1
  local key, task = spec.key, { serial = d.serial }
  d.sources[key] = task
  local starting = true
  local function apply(rows)
    local valid = options(rows)
    if valid then
      task.rows = rows
      local old = d.values[key]
      if spec.kind == "multiselect" then
        local values = {}
        for _, v in ipairs(old) do
          if valid[v] then values[#values + 1] = v end
        end
        d.values[key] = values
        task.removed = #values ~= #old
      elseif old ~= nil and not valid[old] then
        -- 不把已消失的账号或设备静默替换为列表第一项。
        d.values[key], task.removed = nil, true
      end
    end
  end
  local function done(rows)
    if d.sources[key] ~= task or task.finished or not d.ctx.session:is_open() then return end
    task.finished, task.cancel = true, nil
    if starting then return apply(rows) end
    data.update(d, function()
      -- 异步回执只可消费一次。重建失败时原任务保留失败态供重试。
      task = { serial = task.serial, finished = true }
      d.sources[key] = task
      apply(rows)
      data.resolve(d, task.removed and key or nil)
    end)
  end
  local ok, result = pcall(spec.source, d.copy(d.values), done)
  if not task.finished then
    if ok and type(result) == "function" then task.cancel = result
    elseif ok then done(result)
    else done(nil) end
  end
  starting = false
end

function data.resolve(d, changed)
  -- 首次回填期间保留旧值，但阻塞整条下游；上级被替换或失效时才逐级清空。
  local changed_keys, blocked = {}, {}
  if changed then changed_keys[changed] = true end
  for _, spec in ipairs(d.fields) do
    if spec.source then
      local key = spec.key
      local state = availability(d, spec, blocked)
      for _, dep in ipairs(spec.depends_on or {}) do
        if state == "missing" or changed_keys[dep] then
          d.values[key] = spec.kind == "multiselect" and {} or nil
          d.sources[key] = nil
          changed_keys[key] = true
          break
        end
      end
      if not d.visible(spec.visible_when, d.values, true) then state = "missing" end
      if state ~= "ready" then
        d.sources[key], blocked[key] = nil, state
      elseif not d.sources[key] then
        load(d, spec)
        if d.sources[key].removed then changed_keys[key] = true end
      end
    end
  end
end

-- 联动字段加载中、空态和失败时由提示替代输入框，沿用字段的文字设置。
function data.styled(spec, opts)
  opts.font, opts.font_size, opts.selectable = spec.font, spec.font_size, spec.selectable
  return opts
end

function data.notice(ui, d, spec)
  local state = d.sources[spec.key]
  if not state then return p.row(data.styled(spec, { title = spec.label, description = "请先选择上级项目" })) end
  if not state.finished then return p.callout(data.styled(spec, { title = spec.label .. " · 正在加载…" })) end
  local empty = state.rows ~= nil
  return p.callout(data.styled(spec, {
    tone = empty and "neutral" or "warning",
    title = spec.label .. (empty and " · 暂无可选项" or " · 加载失败"),
    action = p.action { label = "重试", on_click = function()
      if ui.draft ~= d or d.sources[spec.key] ~= state then return end
      data.update(d, function()
        d.sources[spec.key] = nil
        data.resolve(d)
      end)
    end },
  }))
end

-- 登录协议、凭据的实际处理均属于插件。挑战和返回值只属于本次授权，不进入 Settings。
function data.authorization(spec)
  return function(ctx, ui)
    local tasks, id = ui.auth, spec.id
    local function start()
      stop(tasks, id)
      local task = {}
      tasks[id] = task
      -- 关窗会先撤销宿主租约，Lua close 可能排在已收到的网络回执之后。
      local function current() return tasks[id] == task and not task.finished and ctx.session:is_open() end
      local function show(challenge)
        if not current() then return end
        task.challenge = challenge
        ctx.session:set {}
      end
      local function finish(result)
        if not current() then return end
        task.finished, task.challenge, task.cancel = true, nil, nil
        task.ok = not not result and pcall(spec.on_success, result, ctx)
        ctx.session:set {}
      end
      ctx.session:set {}
      if not current() then return end
      local ok, cancel = pcall(spec.start, show, finish)
      if ok and type(cancel) == "function" then
        -- start 尚未返回时宿主也能撤销会话，不能遗失此时才拿到的取消函数。
        if current() then task.cancel = cancel
        elseif not task.finished then pcall(cancel) end
      else
        finish(false)
      end
    end
    local task = tasks[id]
    local nodes, actions = {}, {}
    if task and not task.finished then
      local challenge = task.challenge
      nodes[1] = p.callout { title = challenge and challenge.message or "正在等待授权…" }
      if challenge and challenge.qr then
        nodes[#nodes + 1] = p.qrcode { value = challenge.qr, alt = spec.title .. "授权二维码" }
      end
      if challenge and challenge.url then
        nodes[#nodes + 1] = p.link { label = "前往授权", url = challenge.url }
      end
      actions[1] = p.action { label = "取消授权", on_click = function()
        stop(tasks, id)
        ctx.session:set {}
      end }
    else
      if task then
        nodes[1] = p.callout { title = task.ok and "授权成功" or "授权失败或已过期",
          tone = task.ok and "positive" or "warning" }
      end
      actions[1] = p.action { label = task and "重新授权" or "开始授权", on_click = start }
    end
    return p.section { id = "auth:" .. id, title = spec.title, actions = actions, children = nodes }
  end
end

return data
