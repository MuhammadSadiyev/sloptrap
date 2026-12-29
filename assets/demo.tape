Output assets/demo.gif

Set FontSize 15
Set Width 1100
Set Height 640
Set Padding 20
Set Theme "TokyoNight"
Set TypingSpeed 40ms

# 1. Zero-risk instant audit on existing git history
Type "npx sloptrap audit --commits 30"
Enter
Sleep 2.5s

# 2. One-command idempotent hook setup
Type "sloptrap init --agents claude,codex,cursor,gemini,opencode"
Enter
Sleep 2s

# 3. Live Stop hook catches AI slop before handing control back
Type "sloptrap check --format agent"
Enter
Sleep 3s
