-- 只在 require 时执行。所有令牌和构造器都属于当前插件的 VM。
local ui = island.ui
local color = {
  background = "#000000", surface = "#FFFFFF1A",
  primary = "#FFFFFF", secondary = "#EBEBF5B8", tertiary = "#EBEBF58A",
  disabled = "#EBEBF547", icon_disabled = "#FFFFFF40",
  accent = "#0A84FF", positive = "#30D158", warning = "#FF9F0A", destructive = "#FF453A",
}
local gap = { title = 2, inline = 6, controls = 8, columns = 10 }
local size = { icon = 16, cover = 20, minimal = 22, control = 36, action = 38 }
local p = { color = color, gap = gap, size = size }

---@param icon IslandSymbolName
---@param tint IslandColor
---@param key? string
---@param background? IslandColor
---@return IslandView
function p.badge(icon, tint, key, background)
  -- 标准徽标底色取原色透明度的 20%，也可单独指定。
  if not background then
    local alpha = tonumber(tint:sub(8), 16) or 255
    background = tint:sub(1, 7) .. string.format("%02X", math.floor(alpha * 0.2 + 0.5))
  end
  return ui.symbol(icon, { key = key, color = tint, badge = background })
end

---@param title string
---@param subtitle? string
---@return IslandView
function p.titles(title, subtitle)
  local main = ui.text(title, { key = "title", style = "title", color = color.primary, transition = "fade" })
  if not subtitle then return main end
  return ui.vstack { spacing = gap.title, align = "start", main,
    ui.text(subtitle, { key = "sub", style = "subtitle", color = color.secondary, transition = "fade" }),
  }
end

local function timestamp(seconds)
  seconds = math.floor(seconds)
  if seconds < 2 ^ 53 then
    local minutes = math.floor(seconds / 60)
    if minutes < 60 then return string.format("%d:%02d", minutes, seconds % 60) end
    return string.format("%d:%02d:%02d", math.floor(minutes / 60), minutes % 60, seconds % 60)
  end
  -- 超出双精度安全整数范围后，直接除法可能提前进位。用实际秒数的十进制长除同时求小时和余秒。
  local rest = 0
  local hours = string.format("%.0f", seconds):gsub("%d", function(digit)
    local part = rest * 10 + tonumber(digit)
    rest = part % 3600
    return math.floor(part / 3600)
  end):gsub("^0+", "")
  return string.format("%s:%02d:%02d", hours, math.floor(rest / 60), rest % 60)
end

---@param spec IslandCountdownSpec
---@return IslandView
function p.countdown(spec)
  local key, remaining, style = spec.key, spec.remaining, spec.style or "metric"
  assert(type(key) == "string" and key ~= "", "countdown key required")
  assert(type(remaining) == "number" and math.abs(remaining) < math.huge, "finite remaining seconds required")
  assert(style == "metric" or style == "kpi" or style == "caption", "countdown requires tabular digits")
  -- 只读本次快照；最后不足一秒仍显示 0:01，避免提前归零。
  local seconds = math.max(0, math.ceil(remaining))
  return ui.text(timestamp(seconds), { key = key, style = style, color = spec.color, transition = "numeric" })
end

-- LuaJIT 的 %s 按字节匹配，另外排除 Unicode 空白（含不换行空格和全角空格）。
local spaces = "\u{85}\u{a0}\u{1680}\u{2000}\u{2001}\u{2002}\u{2003}\u{2004}\u{2005}\u{2006}"
    .. "\u{2007}\u{2008}\u{2009}\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}"
local function required(text, message)
  assert(type(text) == "string", message)
  for ch in text:gmatch("[^%s\128-\191][\128-\191]*") do
    if not spaces:find(ch, 1, true) then return text end
  end
  error(message)
end

---@param spec IslandChipSpec
---@return IslandView
function p.chip(spec)
  local key = required(spec.key, "chip key required")
  local text = required(spec.text, "chip text required")
  -- %c 只覆盖 NUL 等 ASCII 控制字符，还要拦截正文中的 Unicode 换行、分行和分段符。
  assert(not text:find("%c") and not text:find("\u{85}") and not text:find("\u{2028}")
      and not text:find("\u{2029}"), "single-line chip text required")
  local tint = spec.color or color.secondary
  local inset, glyph = gap.controls, 12
  return ui.zstack { key = key, frame = { w = "fit" }, align = "start",
    -- 空轨道只提供随内容伸缩的圆底，不产生按钮命中区或悬停反馈。
    ui.progress(0, { frame = { h = size.cover } }),
    -- 图标占左内边距，窄 Slot 只截字；增删图标不改变文字相对 Key 的子路径。
    ui.text(text, { style = "caption", transition = "fade", color = tint,
      padding = { x = inset, y = 3, left = spec.icon and (inset + glyph + gap.inline) } }),
    spec.icon and ui.symbol(spec.icon, { size = glyph, color = tint, padding = { left = inset, top = 4 } }),
  }
end

---@param icon IslandSymbolName
---@param tint IslandColor
---@param value number
---@param side number
---@param glyph number
---@return IslandView
function p.dial(icon, tint, value, side, glyph)
  return ui.zstack {
    ui.ring(value, { key = "ring", color = tint, frame = { w = side, h = side } }),
    ui.symbol(icon, { key = "icon", size = glyph, color = tint }),
  }
end

-- 只读行固定子节点顺序，宿主按行 Key 和相对子路径迁移，避免多行共用子 Key。
---@param spec IslandStatusSpec
---@return IslandView
function p.status(spec)
  return ui.hstack { key = required(spec.key, "status key required"), spacing = gap.inline,
    ui.symbol(required(spec.icon, "status icon required"), { size = size.icon, color = spec.color }),
    ui.text(required(spec.label, "status label required"), { color = color.primary, transition = "fade" }),
  }
end

---@param spec IslandMetricSpec
---@return IslandView
function p.metric(spec)
  local value = spec.value
  local n = type(value) == "number" and value
      or type(value) == "string" and not value:find("[%s%c]") and tonumber(value)
  assert(n and math.abs(n) < math.huge, "metric requires a finite value")
  local style = spec.style
  assert(style == nil or style == "metric" or style == "kpi", "metric style must be metric or kpi")
  return ui.hstack { key = required(spec.key, "metric key required"), spacing = gap.inline, align = "end",
    ui.text(tostring(value), { style = style or "metric", color = spec.color, transition = "numeric" }),
    ui.text(required(spec.unit, "metric unit required"), {
      style = style == "kpi" and "subtitle" or "caption", color = color.secondary, transition = "fade",
    }),
  }
end

---@param spec IslandProgressRowSpec
---@return IslandView
function p.progress_row(spec)
  local value = spec.value
  assert(type(value) == "number" and value >= 0 and value <= 1, "progress_row value must be in [0, 1]")
  -- 在原比例上比较半个百分点，避免 0.145 乘 100 后略小于 14.5；完成前最多显示 99%。
  local percent = value == 0 and 0 or math.floor(value * 100)
  if percent < 99 and value >= (percent + 0.5) / 100 then percent = percent + 1 end
  return ui.hstack { key = required(spec.key, "progress_row key required"), spacing = gap.controls,
    ui.progress(value, { color = spec.color }),
    -- 为 100% 预留整列，进位时不能反向挤短轨道。
    ui.zstack { align = "end", frame = { w = 36 },
      ui.text(percent .. "%", { style = "metric", color = color.primary, transition = "numeric" }),
    },
  }
end

---@class IslandAction
---@field key string
---@field label? string
---@field icon? IslandSymbolName
---@field size? number
---@field accent? IslandColor
---@field disabled? boolean
---@field loading? boolean
---@field selected? boolean
---@field accessible_name? string
---@field on_click? fun()

---@param actions IslandAction[]
---@return IslandView
function p.actions(actions)
  assert(#actions >= 1 and #actions <= 3, "actions requires 1–3 columns")
  local row = { spacing = gap.columns }
  for i, a in ipairs(actions) do
    required(a.key, "action key required")
    assert(a.icon ~= nil or a.label ~= nil, "action icon or label required")
    if a.disabled then
      assert(a.on_click == nil, "disabled action cannot have a callback")
    end
    local icon = a.icon ~= nil and ui.symbol(required(a.icon, "action icon required"),
      { size = a.size or size.icon, color = color.primary })
    local label = a.label ~= nil and ui.text(required(a.label, "action label required"),
      { color = color.primary, transition = "fade" })
    -- 单图标和单文本保留原子路径，组合时整组居中且只提供一个焦点。
    local child = icon and label and ui.hstack { spacing = gap.inline, icon, label } or icon or label
    row[i] = ui.button(child, a.on_click, {
      key = a.key, frame = { w = "fill", h = size.action }, accent = a.accent,
      disabled = a.disabled, loading = a.loading, selected = a.selected,
      accessible_name = a.accessible_name == nil and (a.label or a.icon) or a.accessible_name,
    })
  end
  return ui.hstack(row)
end

---@param spec IslandTimelineSpec
---@return IslandView
function p.timeline(spec)
  local key, seek = spec.key, spec.on_seek
  local position, duration = spec.position, spec.duration
  assert(type(key) == "string" and key ~= "", "timeline key required")
  assert(type(duration) == "number" and duration > 0 and duration < math.huge, "positive finite duration required")
  assert(type(position) == "number" and math.abs(position) < math.huge, "finite position required")
  assert(seek == nil or type(seek) == "function", "on_seek must be a function")

  -- 轨道与时标共用越界修正后的秒数；只在显示时舍去小数。
  position = math.max(0, math.min(position, duration))
  local value, opts = position / duration, { key = key, color = spec.color }
  local bar = seek and ui.slider(value, function(v) seek(v * duration) end, opts)
      or ui.progress(value, opts)
  return ui.vstack { spacing = gap.controls, align = "start",
    bar,
    ui.hstack { spacing = gap.controls,
      ui.text(timestamp(position), { key = key .. ":pos", style = "caption", color = color.tertiary, transition = "numeric" }),
      ui.spacer(0),
      ui.text(timestamp(duration), { key = key .. ":dur", style = "caption", color = color.tertiary, transition = "fade" }),
    },
    spec.controls and ui.spacer(0),
    spec.controls,
  }
end

---@class IslandPresentationSpec
---@field size IslandExpandedTier|IslandSlotSize # "xl" 和分栏尺寸表仅用于 p.activity。
---@field header_height? number # M/L/XL 顶行高度（DIP）；0 时只显示 bottom。
---@field icon IslandSymbolName
---@field color IslandColor
---@field background? IslandColor
---@field title string
---@field subtitle? string
---@field compact_title? boolean
---@field status? IslandView
---@field trailing? IslandView
---@field bottom? IslandView

---@param spec IslandPresentationSpec
---@return IslandViews
function p.alert(spec)
  local icon = ui.symbol(spec.icon, { key = "icon", size = size.icon, color = spec.color })
  local leading = icon
  if spec.compact_title then
    leading = ui.hstack { spacing = gap.inline, icon,
      ui.text(spec.title, { key = "title", color = color.primary, transition = "fade" }),
    }
  end
  return {
    compact = { leading = leading, trailing = spec.status },
    expanded = {
      size = assert(spec.size, "size required"),
      header_height = spec.header_height,
      leading = p.badge(spec.icon, spec.color, "icon", spec.background),
      center = p.titles(spec.title, spec.subtitle),
      trailing = spec.trailing, bottom = spec.bottom,
    },
  }
end

---@param spec IslandPresentationSpec
---@return IslandViews
function p.activity(spec)
  local views = p.alert(spec)
  views.minimal = ui.symbol(spec.icon, { key = "icon", size = size.icon, color = spec.color })
  return views
end

-- 反馈只决定内容与档位，打扰等级和停留时间仍由 Alert 的 Channel 决定。
local feedback = {
  info = { "Info", color.accent }, success = { "Check", color.positive },
  warning = { "Warning", color.warning }, error = { "Error", color.destructive },
}

local function single_line(text)
  required(text, "non-blank feedback text required")
  assert(not (text:find("%c") or text:find("\u{85}") or text:find("\u{2028}") or text:find("\u{2029}")),
    "single-line feedback text required")
end

---@param spec IslandFeedbackSpec
---@return IslandViews
function p.feedback(spec)
  local style = assert(feedback[spec.kind], "unknown feedback kind")
  single_line(spec.title)
  if spec.subtitle ~= nil then single_line(spec.subtitle) end
  local action = spec.action
  assert(action == nil or type(action) == "table", "invalid feedback action")
  if action then
    -- 与顶行重复的 Key 会退化为路径身份，导致旧点击触发替换后的动作。
    assert(action.key ~= "icon" and action.key ~= "title" and action.key ~= "sub", "reserved feedback key")
    if action.label ~= nil then single_line(action.label) end
  end
  return p.alert {
    icon = style[1], color = style[2], title = spec.title, subtitle = spec.subtitle,
    compact_title = true, size = action and "m" or "s",
    bottom = action and p.actions { action },
  }
end

return p
