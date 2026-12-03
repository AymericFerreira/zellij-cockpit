# The look of every clip: the same size, font and theme, so the joined
# video looks like one piece.
#
# The terminal is a window on a dark backdrop. demo/record.py adds a strip
# under it for the captions and the key badges, up to 1920x1080, with the
# same backdrop color.
#
# The colors are those of a near-black Ghostty: the background, the text,
# black, red, green, yellow, blue, bright red, bright green, bright blue and
# bright white come from a real screenshot. The others are Ghostty's
# defaults.
#
# JetBrains Mono has no ◐. It comes from DejaVu Sans Mono in CI, or Adwaita
# Mono: other fonts clip it.
Set Shell bash
Set FontFamily "JetBrains Mono,JetBrainsMono Nerd Font,DejaVu Sans Mono,Adwaita Mono,Noto Color Emoji"
Set FontSize 16
Set Width 1920
Set Height 950
Set Margin 48
Set MarginFill "#141518"
Set Padding 22
Set BorderRadius 12
Set WindowBar Colorful
Set WindowBarSize 36
Set Theme { "name": "Cockpit Demo", "background": "#22252A", "foreground": "#E6E6E6", "selection": "#3A3A3A", "cursor": "#E6E6E6", "cursorAccent": "#22252A", "black": "#1D1F23", "red": "#D7665A", "green": "#A1C281", "yellow": "#EEC226", "blue": "#6CB4E6", "magenta": "#B294BB", "cyan": "#8ABEB7", "white": "#C5C8C6", "brightBlack": "#666666", "brightRed": "#F09656", "brightGreen": "#AFCB94", "brightYellow": "#E7C547", "brightBlue": "#B7D6FB", "brightMagenta": "#C397D8", "brightCyan": "#70C0B1", "brightWhite": "#FFFFFF" }
Set Framerate 30
Set CursorBlink false
# Calm typing: a viewer reads along.
Set TypingSpeed 120ms
Set WaitTimeout 30s
