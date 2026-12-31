# The desktops the test bench runs handOs in: XFCE on X11 and labwc on Wayland, neither with a
# screen or a sound card. The programs under test are mounted, not installed.
FROM debian:trixie-slim

ENV DEBIAN_FRONTEND=noninteractive LANG=C.UTF-8
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      # XFCE
      xvfb xfwm4 xfce4-panel xfce4-session xfce4-settings xfdesktop4 thunar mousepad \
      xfce4-terminal xterm adwaita-icon-theme greybird-gtk-theme dbus-x11 at-spi2-core \
      # Wayland, drawn by the processor
      labwc foot mesa-vulkan-drivers libgl1-mesa-dri xwayland \
      # What handOs links against and what its tracker loads
      libasound2t64 libasound2-plugins libxkbcommon0 libwayland-client0 libgles2 libegl1 \
      libgl1 libglib2.0-0t64 \
      # A loudspeaker nobody hears
      pulseaudio pulseaudio-utils \
      # To watch what happens
      python3 python3-gi python3-gi-cairo gir1.2-gtk-3.0 ffmpeg wf-recorder grim wlr-randr \
      xdotool xclip wl-clipboard x11-utils x11-xserver-utils \
      fonts-dejavu-core fonts-noto-core \
 && rm -rf /var/lib/apt/lists/* \
 # The tracker's Python may be mounted from the home of root.
 && chmod 755 /root

RUN useradd --create-home --uid 1000 hand
USER hand
WORKDIR /home/hand
# Docker would create them for root, as the way to the tracker's model.
RUN mkdir -p .local/share/handos .local/state
