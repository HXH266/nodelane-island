local p, ui = island.prefs, island.ui
island.preferences {
  mount = function(ctx)
    local session = ctx.session
    assert(rawequal(ctx.secrets, island.secrets))
    session:set { label = "草稿" }
    local function action(label)
      return p.action { label = label, on_click = "record", icon = "Refresh", style = "primary" }
    end
    return {
      state = { label = "未打开", result = "" },
      actions = {
        record = function(payload, current)
          assert(rawequal(current, session))
          current:set { result = payload or "clicked" }
        end,
      },
      view = function(s, current)
        assert(rawequal(current, session) and rawequal(s, session.state))
        local empty = p.empty {
          title = "尚无账号", description = "添加账号", icon = "Info",
          primary_action = action("新建"), quick_picks = { action("导入") },
        }
        local badge = p.badge { text = "在线", icon = "Check", tone = "positive" }
        local meter = p.meter { value = 70, max = 100, text = "70%", sub = "已用", tone = "warning", markers = { 75, 95 } }
        local entity = p.entity_item {
          id = "local", title = "本机", subtitle = "CLI", icon = "\u{E756}", badges = { badge }, meter = meter,
          status_tone = "accent", enabled = true, on_toggle = "record", on_edit = "record", on_delete = "record",
          quick_actions = { action("同步") },
        }
        return p.page {
          tabs = {
            { id = "accounts", title = s.label, actions = { action("同步") }, children = {
              p.section { title = "账号", description = "用量", collapsible = true, actions = { action("添加") }, children = {
                p.row { title = "策略", description = "修改", icon = "Clock", badge = badge,
                  modified = true, on_reset = "record", trailing = p.toggle { label = "同步", value = true, on_change = "record" } },
                p.summary_strip { items = { { label = "已用", value = "70%", sub = "本月", tone = "accent", icon = "Clock" }, { label = "剩余", value = 30 } } },
                p.collection { items = { entity }, empty = empty, reorderable = true, on_reorder = "record" },
                p.template_picker { items = { { id = "cli", title = "本机", description = "CLI", icon = "\u{E756}" } }, on_select = "record" },
                p.island_preview { view = {
                  compact = { leading = ui.symbol("Clock"), trailing = ui.text("70%") },
                  minimal = ui.ring(0.7), expanded = { size = "l", center = ui.text("monthly"), bottom = ui.progress(0.7) },
                }, accent = ui.color.fixed("#FF8800") },
              } },
              p.setting { key = "low" }, p.settings_section { title = "阈值", keys = { "low", "high" } }, p.settings_section {},
            } },
            { id = "status", title = s.result, children = {
                p.callout { tone = "warning", title = "失败", message = "请重试", action = action("重试") },
                empty, badge, meter, entity,
                p.action { label = "取消", style = "subtle", on_click = function(_, active) active:set { result = "inline" } end },
                p.action { label = "已禁用", disabled = true, on_click = function() error("disabled") end },
            } },
          },
          subview = p.subview {
            title = "编辑", on_close = "record", footer_actions = { action("保存") }, children = {
              p.secret { label = "凭据", has_value = true, masked_hint = "••••", placeholder = "API key", on_change = "record", on_clear = "record" },
              p.range_pair { low = 10, high = 20, min = 5, max = 100, step = 1, unit = "%", on_change = "record", on_reset = "record" },
              p.slider { value = 3, min = 1, max = 5, step = 0.5, unit = "s", on_change = "record" },
              p.number { value = 2.5, on_change = "record" },
              p.select { value = 2, options = { { value = "auto", label = "自动" }, { value = 2, label = "手动" } }, on_change = "record" },
              p.text { value = "draft", placeholder = "URL", validation_error = "端点无效", on_change = "record" },
              p.tags { value = { "dev", 1, 2.5 }, on_change = "record" },
              p.color { value = "#FF8800", presets = { "#000000" }, on_change = "record" },
            },
          },
        }
      end,
    }
  end,
}
