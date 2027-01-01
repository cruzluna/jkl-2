#!/usr/bin/env bash

get_tmux_option() {
  local option="$1"
  local default="$2"
  local value
  value="$(tmux show-option -gqv "$option")"
  if [ -n "$value" ]; then
    echo "$value"
  else
    echo "$default"
  fi
}

get_tmux_popup_dimension() {
  local option="$1"
  local default="$2"
  local value

  value="$(get_tmux_option "$option" "$default")"
  if [[ "$value" =~ ^[0-9]+%?$ ]]; then
    echo "$value"
  else
    echo "$default"
  fi
}

resolve_binding_key() {
  local option_name="$1"
  local default_key="$2"
  local legacy_option_name="${3:-}"

  local key
  key="$(tmux show-option -gqv "$option_name")"
  if [ -n "$key" ]; then
    echo "$key"
    return
  fi

  if [ -n "$legacy_option_name" ]; then
    key="$(tmux show-option -gqv "$legacy_option_name")"
    if [ -n "$key" ]; then
      echo "$key"
      return
    fi
  fi

  echo "$default_key"
}

bind_prefix_key() {
  local option_name="$1"
  local default_key="$2"
  shift 2

  local legacy_option_name=""
  if [ $# -gt 0 ] && [[ "$1" == @* ]]; then
    legacy_option_name="$1"
    shift
  fi

  local key
  key="$(resolve_binding_key "$option_name" "$default_key" "$legacy_option_name")"

  # Users can disable a binding by setting the key option to an empty value or "none".
  if [ -z "$key" ] || [ "$key" = "none" ]; then
    return
  fi

  local force_bind
  force_bind="$(get_tmux_option "@jkl_force_bind_keys" "off")"

  # Avoid overriding existing user/default tmux keybindings unless explicitly requested.
  if [ "$force_bind" != "on" ] && tmux list-keys -T prefix "$key" >/dev/null 2>&1; then
    return
  fi

  tmux bind-key "$key" "$@"
}

agent_view_popup_width="$(get_tmux_popup_dimension "@jkl_agent_view_popup_width" "40%")"
agent_view_popup_height="$(get_tmux_popup_dimension "@jkl_agent_view_popup_height" "40%")"

bind_prefix_key "@jkl_key_agent_view" "f" "@jkl_key_tui" display-popup -E -w "$agent_view_popup_width" -h "$agent_view_popup_height" "jkl tui"
bind_prefix_key "@jkl_key_context" "W" command-prompt -p "Context for #S:" "set-option -g @jkl_context_input \"%%%\" ; run-shell \"jkl upsert #{q:session_name} --session-id #{q:session_id} --context=#{q:@jkl_context_input}\" ; set-option -gu @jkl_context_input"
bind_prefix_key "@jkl_key_edit" "e" display-popup -E -w 40% -h 40% "nvim ~/.config/jkl/session_context.json"
bind_prefix_key "@jkl_key_pane_state" "S" run-shell 'tmux display-popup -E -w 30% -h 20% "jkl tui --pane-state --session-name #{q:session_name} --pane-id #{q:pane_id}"'

tmux set-hook -g session-renamed "run-shell \"jkl rename #{q:hook_session} #{q:hook_session_name}\""
