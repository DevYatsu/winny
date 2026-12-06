# dmgbuild settings for the installer window. Run through scripts/dmg.sh,
# which runs from the repo root and passes the app path with -D.
import os.path

app = defines["app"]  # noqa: F821 (injected by dmgbuild)

format = "UDZO"
filesystem = "HFS+"
files = [app]
symlinks = {"Applications": "/Applications"}
icon = os.path.join(app, "Contents", "Resources", "AppIcon.icns")

# dmgbuild pairs background@2x.png with it into a HiDPI TIFF for Retina screens.
background = os.path.abspath("packaging/dmg/background.png")
window_rect = ((200, 120), (660, 400))
default_view = "icon-view"
show_status_bar = False
show_tab_view = False
show_toolbar = False
show_pathbar = False
show_sidebar = False
show_icon_preview = False

# Centers must match ICON_Y, LEFT_X and RIGHT_X used to draw the background arrow.
icon_size = 128
text_size = 13
icon_locations = {
    os.path.basename(app): (170, 190),
    "Applications": (490, 190),
}
