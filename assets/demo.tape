Output assets/demo.gif

Set FontSize 15
Set Width 960
Set Height 540
Set Padding 16
Set Theme "TokyoNight"
Set TypingSpeed 28ms

# 1. Audit recent git history
Type "sloptrap audit --commits 15"
Enter
Sleep 3s

# 2. Wire agent hooks
Ctrl+L
Type "sloptrap init --agents claude,cursor,opencode"
Enter
Sleep 2.4s

# 3. Live blocking check on uncommitted slop edits
Ctrl+L
Type "sloptrap check --format agent"
Enter
Sleep 3.2s
