# The screencast's shell. The prompt names a made-up user and host, so the
# frames show nothing of the machine that made them.
PS1='\[\e[1;32m\]dev@laptop\[\e[0m\]:\[\e[1;34m\]\w\[\e[0m\]\$ '
PROMPT_COMMAND='printf "\e]0;dev@laptop:%s\a" "${PWD/#$HOME/\~}"'
# The title shows what's running, as many shells' settings do.
PS0='\e]0;$(history 1 | sed "s/^ *[0-9]*[* ] *//")\a'
HISTFILE=
alias ls='ls --color=auto'
