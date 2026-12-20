#!/bin/sh
# Run from the project root with ImageMagick 7 and TeX Gyre Heros Regular 2.004.
# tools/decals.sh /path/to/texgyreheros-regular.otf
set -eu

# Set Raide and Spår at 3× size. Trim the ends of R, p, and both a shapes,
# square the dot on i, and leave the smaller ring clear of the second a.
magick -density 72 -size 1056x192 xc:black -font "$1" -pointsize 146 -kerning 14 \
    -fill white -stroke white -strokewidth 6 \
    -annotate +21+144 R -annotate +136+144 a -annotate +229+144 i -annotate +277+144 de \
    -annotate +673+144 Sp -annotate +880+144 a -annotate +974+144 r \
    -stroke none -fill black \
    -draw 'polygon 117.5,120 120,150 130,150 130,120
           rectangle 785,174 816,181
           polygon 208.5,120 211,150 220,150 220,120
           translate 744,0
           polygon 208.5,120 211,150 220,150 220,120' \
    -draw 'rectangle 232,32 261,61' -fill white -draw 'rectangle 237,36 254,52' \
    -fill none -stroke white -strokewidth 5 -draw 'circle 917,44 925.5,44' \
    -duplicate 2 -append -fill white -strokewidth 6 \
    -annotate +516+144 1 -annotate +516+336 2 -annotate +516+528 3 \
    -alpha copy -fill white -colorize 100 -depth 8 -strip src/decals.png
