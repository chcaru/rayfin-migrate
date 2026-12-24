# Measured Tableau continuous palettes

These colours were measured from rendered legends of public Tableau workbooks.
They are not Tableau's palette definitions. Each row is one named ramp, low to
high, with one-way (sequential) or two-sided (diverging) RGB interpolation.

We matched the worksheet's colour field and the legend in a saved, lossless
raster at device scale 1. We took samples only where the source had no colour
opacity setting. We excluded the one-pixel border and read every pixel centre
along the native strip (at least 90 pixels), checking that parallel traces
agreed within one level per channel. We fitted an evenly spaced series of
colours to the middle pixel row by least squares in sRGB, tried odd counts up
to 25, and rounded to 8-bit channels before checking the other rows. The error
stops improving at 11 colours for the one-way ramps and 23 for the two-sided
ramps.

The limits are 3/255 per RGB channel and CIE76 ΔE 2, with up to half a native
pixel of position allowance beside a diverging centre. Held-out checks used
the worksheet's own continuous bounds, reversal, centre and steps. For a legend
drawn with opacity, we blended the prediction over the same white background
and compared the paint, not an estimate obtained by undoing the blend. For a
stepped legend we compared the solid plateau interiors. For marks we compared
solid, chromatic paint against colours predicted from captured numeric values.
Where several values were possible, this checks the set of colours, not the
identity of each mark.

| Ramp | Row source: native strip, worst channel/255 and ΔE | Held-out worksheets and worst errors (channel/255, ΔE) |
|---|---|---|
| `blue_10_0` | 1: automatic, smooth one-way legend, 125 px (1, 0.84) | 2 and 3: two named, smooth mark checks in the same workbook (1, 0.83; 1, 0.66). |
| `orange_blue_diverging_10_0` | 1: named smooth legend, no settings, 118 px (1, 0.85) | 2–18: 17 bars in another workbook with fixed bounds and centre, 13 reversed (1, 1.10 across the group). 19: another workbook's six-step automatic legend (1, 0.73). 20: another workbook's smooth automatic marks, data spanning zero (1, 0.64). 21: same workbook's smooth automatic marks, data spanning zero (1, 0.71). |
| `red_black_10_0` | 1: named smooth legend, no settings, 234 px (1, 0.83) | 2: another workbook's legend, fixed bounds and centre, full range and 137/255 opacity (1, 0.72). 3: another workbook's marks, fixed low bound (1, 0.49); the check also passes with the ramp reversed (1, 0.36), so it does not test direction. Its clipped legend missed the limit with the half-pixel allowance (4, 2.56) and without it (9, 4.23), and was not used to fit or certify the row. |
| `tableau-blue` | 1: named smooth one-way legend, no settings, 496 px (1, 0.90) | 2: another workbook's marks, include totals (2, 0.78). |

The first stop of `orange_blue_diverging_10_0` is `#9e3d22`: all 15 pixel rows
give green 60.9, while the middle row alone gives 60.3. A 20-pixel plateau in
the six-step witness is exactly `#9e3d22`.

The `blue_10_0` row comes from an automatic legend. The strip alone cannot
establish a stop count: two counts (9 and 11) are within one channel level. We
used 11, where the joint channel and perceptual errors bottom out before the
channel error rises. The two worksheets that write `blue_10_0` and draw its
colours establish the name. Both are in the workbook that supplied the strip;
there is no independent workbook witness. The table does not change automatic
colour selection.

In the six-step witness the two sides sample the two halves of the ramp
separately. The app already uses that rule for diverging step colours and
end-to-end sampling for sequential step colours. The table changes neither
this rule nor how the app clips its legend.

When a worksheet gains a ramp, other colour scales in the workbook may get
new generated identifiers, even on a different field, but their colours and
settings stay the same.
