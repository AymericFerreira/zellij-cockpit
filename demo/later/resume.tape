# R lists the past conversations of the row's repo. Enter resumes one in a
# new tab.
Source demo/common/settings.tape
Source demo/common/start.tape

Sleep 1.5s
Type "R"
Wait+Screen /Move auth tokens to the keyring/
Sleep 2.5s
Down
Sleep 1.5s
Enter
Wait+Screen /resumed conversation c-21bd/
Sleep 3s

Source demo/common/stop.tape
