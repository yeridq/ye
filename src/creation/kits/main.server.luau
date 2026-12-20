local ReplicatedStorage = game:GetService("ReplicatedStorage")
local Players = game:GetService("Players")
local Signal = require(ReplicatedStorage.Shared.Signal)
local joined = Signal.new()

joined.connect(function(player)
    print(player.Name .. " joined")
end)

Players.PlayerAdded:Connect(joined.fire)
