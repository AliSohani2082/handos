---
title: Run as a service
description: Start handOs with your graphical session and bind a key to wake or sleep it.
---

Use the supplied systemd user unit to run handOs with your graphical session. The unit requires `graphical-session.target` and restarts the daemon one second after a failure.

## Pass the session environment

The user manager needs the environment of the desktop you want handOs to control. On Wayland the daemon uses `WAYLAND_DISPLAY`. Hyprland also uses `HYPRLAND_INSTANCE_SIGNATURE` for features such as finding the focused screen. Under uwsm the session environment is imported for you.

For a Hyprland session that needs an explicit import, add this line to your Hyprland configuration before your next login:

```ini
exec-once = dbus-update-activation-environment --systemd WAYLAND_DISPLAY HYPRLAND_INSTANCE_SIGNATURE XDG_CURRENT_DESKTOP
```

To import into the current session, run the command after `exec-once =` in a terminal in that session. For an X11 login, the user manager needs `DISPLAY` and whatever X11 authentication your session requires. Use `systemctl --user show-environment` to check what the manager sees.

## Install and start the service

Stop any daemon you started by hand. From the checkout, run:

```bash
install -Dm644 packaging/systemd/handos.service ~/.config/systemd/user/handos.service
systemctl --user daemon-reload
systemctl --user enable --now handos
systemctl --user status handos
```

The unit starts `~/.cargo/bin/handos` and includes `~/.local/bin` on its `PATH` for the tracker. If you install elsewhere, adjust the unit's executable or tracker path to match. If the service fails because `graphical-session.target` is inactive, use `handos daemon` from your desktop terminal or configure your session manager to start that target.

## Bind a key

On Hyprland, add this binding to your configuration and reload it:

```ini
bind = SUPER, H, exec, handos toggle
```

On other desktops, use the desktop's shortcut settings or configuration to run the same command. Use the full path to `handos` if your shortcut runner cannot find it. The command talks to the daemon in your session.

If you want the camera off while handOs sleeps, set this in your settings file:

```yaml title="handos.yaml"
clutch:
  wake: hotkey
```

With this setting, use the shortcut or `handos wake` to wake it again. Run `handos apply` after editing the settings.

## Read the log

```bash
journalctl --user -u handos -f
```

Press Ctrl+C to leave the journal. Use `handos logs` for recent daemon and script messages from the running instance.

## Update or remove the service

Update both programs as described in [Install handOs](/start/install/). If the unit changed, install it again and run `systemctl --user daemon-reload`. Then run `systemctl --user restart handos` to use the new programs and check the service status.

To stop it for this session, run `systemctl --user stop handos`. To remove the supplied service:

```bash
systemctl --user disable --now handos
rm ~/.config/systemd/user/handos.service
systemctl --user daemon-reload
```

## Next

- [Troubleshooting](/use/troubleshooting/)
- [Files and directories](/reference/files/)
