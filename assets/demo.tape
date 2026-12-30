Output assets/demo.gif

Set FontSize 15
Set Width 920
Set Height 520
Set Padding 20
Set Theme "TokyoNight"
Set TypingSpeed 25ms

# Scene 1: Audit recent git history
Type "sloptrap audit --commits 15"
Enter
Sleep 3s

# Scene 2: Wire agent hooks + live check on uncommitted slop edits
Ctrl+L
Type "sloptrap init --agents claude,cursor,opencode"
Enter
Sleep 1.8s

Type "sloptrap check"
Enter
Sleep 3.4s
