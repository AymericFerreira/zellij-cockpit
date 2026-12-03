# Title: Usage at a glance
# About: The load of this computer and what Claude costs today, always in view
Source demo/common/settings.tape
Source demo/common/start.tape

Env CAPTION "The right of the top bar shows the load and the usage"
Sleep 3.5s
Env CAPTION "CPU and memory of this computer"
Sleep 3s
Env CAPTION "Claude today: what it cost, and the tokens"
Sleep 3s
Env CAPTION "The 5-hour window: how much is used, and when it resets"
Sleep 3.5s
Env CAPTION "The numbers follow your work"
Sleep 1s
Env CUE "usage cpu=64 mem=12.6 cost=5.37 tokens=1410000 used=0.56 left=118"
Ctrl+]
Wait+Screen /\$5\.37/
Sleep 2.5s
Env CAPTION "Near the limit, the window changes color"
Sleep 1s
Env CUE "usage cpu=78 mem=13.9 cost=6.94 tokens=1880000 used=0.91 left=41"
Ctrl+]
Wait+Screen /\$6\.94/
Sleep 3.5s

Source demo/common/stop.tape
