local h = handos

h.on_ready(function()
    local previous = h.store.get("count")
    local count = if type(previous) == "number" then previous + 1 else 1
    h.store.set("count", count)
    local label = require("label") :: any
    h.log.info(label(count))
end)
