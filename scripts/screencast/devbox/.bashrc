# devbox's shell. Its host name is devbox's, for the prompt and for the
# titles the system's bashrc sets.
HOSTNAME=devbox
# A powerline prompt, unlike the laptop's, so a terminal here doesn't pass
# for one there.
PS1='\[\e[30;43m\]  devbox \[\e[33;46m\]\[\e[30m\] \w \[\e[0;36m\]\[\e[0m\] '
PROMPT_COMMAND=('printf "\e]0;%s@%s:%s\a" "$USER" "$HOSTNAME" "${PWD/#$HOME/\~}"')
HISTFILE=
alias ls='ls --color=auto'
