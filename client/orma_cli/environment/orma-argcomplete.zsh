# shellcheck shell=bash
if ! command -v compdef > /dev/null 2>&1; then
  autoload -U +X compinit && compinit
fi
if command -v register-python-argcomplete > /dev/null 2>&1; then
  eval "$(register-python-argcomplete --shell zsh orma)"
elif command -v register-python-argcomplete3 > /dev/null 2>&1; then
  # argcomplete 1.x (Ubuntu 22.04) writes no zsh script: its bash one runs under bashcompinit.
  autoload -U +X bashcompinit && bashcompinit
  eval "$(register-python-argcomplete3 orma)"
fi
