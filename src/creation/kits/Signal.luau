local Signal = {}

function Signal.new()
    local event = Instance.new("BindableEvent")
    return {
        connect = function(callback: (...any) -> ())
            return event.Event:Connect(callback)
        end,
        fire = function(...: any)
            event:Fire(...)
        end,
        destroy = function()
            event:Destroy()
        end,
    }
end

return Signal
