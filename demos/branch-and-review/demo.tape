# Branch and review: a fork, a merge request, a merge, an undo
# Rendered by scripts/record-demos.sh, which runs it in a fresh directory holding a
# copy of demo.py and pace.sh, and moves demo.mp4 to site/assets/demos/branch-and-review.mp4.
Output demo.mp4

Set Shell "bash"
Set FontSize 16
Set Width 1200
Set Height 700
Set Padding 24
Set Theme "Catppuccin Mocha"
Set TypingSpeed 45ms

# pace.sh (written by the recorder) paces the output so the recording lasts about 70 s.
Hide
Type "source pace.sh && clear"
Enter
Show

Sleep 1s
Type "python demo.py"
Sleep 600ms
Enter
Wait@120s
Sleep 4s
