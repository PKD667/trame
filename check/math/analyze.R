#!/usr/bin/env Rscript
# Statistical analysis and pure black-and-white SVG figures for trame::math SIMD benchmarks.
#
# Reads raw paired repetition TSV from `math_bench --raw` and writes:
#   <out>/data/math-simd-summary.tsv
#   <out>/figures/math-simd-speedup-f64.svg
#   <out>/figures/math-simd-speedup-f32.svg
#   <out>/figures/math-simd-latency.svg
#   <out>/simd.md
#
# Graphics follow pure black (#000000) on pure white (#ffffff), monospace labels,
# honest log scales with units, two significant figures on chart annotations, and
# zero color, grey, gradients, or rasters.

args <- commandArgs(trailingOnly = TRUE)
input_path <- NULL
out_dir <- NULL
i <- 1L
while (i <= length(args)) {
  if (args[i] == "--input" && i < length(args)) {
    input_path <- args[i + 1L]
    i <- i + 2L
  } else if (args[i] == "--out-dir" && i < length(args)) {
    out_dir <- args[i + 1L]
    i <- i + 2L
  } else {
    stop("usage: analyze.R --input RAW.tsv --out-dir DIR")
  }
}
if (is.null(input_path) || is.null(out_dir)) {
  stop("usage: analyze.R --input RAW.tsv --out-dir DIR")
}

dir.create(file.path(out_dir, "data"), recursive = TRUE, showWarnings = FALSE)
dir.create(file.path(out_dir, "figures"), recursive = TRUE, showWarnings = FALSE)

# Parse provenance header lines (`# key: value`)
raw_lines <- readLines(input_path, warn = FALSE)
meta <- list()
for (ln in raw_lines) {
  if (!startsWith(ln, "#")) break
  m <- regexec("^#\\s*([^:]+):\\s*(.*)$", ln)
  parts <- regmatches(ln, m)[[1]]
  if (length(parts) == 3L) {
    meta[[trimws(parts[2])]] <- trimws(parts[3])
  }
}
get_meta <- function(k, fallback = "unknown") {
  if (!is.null(meta[[k]]) && nzchar(meta[[k]])) meta[[k]] else fallback
}

df <- read.delim(input_path, comment.char = "#", stringsAsFactors = FALSE, check.names = FALSE)
stopifnot(all(c("dtype", "function", "rep", "n", "scalar_ns_per_elem", "simd_ns_per_elem", "speedup") %in% names(df)))

# Explicit deterministic bootstrap seed
BOOT_SEED <- 20261127L
BOOT_B <- 2000L
set.seed(BOOT_SEED)

sig2 <- function(x) {
  if (is.na(x) || x == 0) return("0")
  places <- 1L - floor(log10(abs(x)))
  val <- round(x, places)
  if (places >= 0L) sprintf(paste0("%.", places, "f"), val) else sprintf("%.0f", val)
}

fmt_p <- function(p) {
  if (is.na(p)) return("NA")
  if (p < 1e-4) return("<1e-4")
  sprintf("%.4f", p)
}

boot_median_ci <- function(x, B = BOOT_B) {
  n <- length(x)
  meds <- numeric(B)
  for (b in seq_len(B)) {
    meds[b] <- median(x[sample.int(n, n, replace = TRUE)])
  }
  unname(quantile(meds, probs = c(0.025, 0.975), names = FALSE))
}

# Aggregate per (dtype, function)
pairs <- unique(df[, c("dtype", "function")])
pairs <- pairs[order(pairs$dtype, pairs[["function"]]), , drop = FALSE]

rows <- vector("list", nrow(pairs))
for (k in seq_len(nrow(pairs))) {
  dt <- pairs$dtype[k]
  fn <- pairs[["function"]][k]
  sub <- df[df$dtype == dt & df[["function"]] == fn, , drop = FALSE]
  sc <- sub$scalar_ns_per_elem
  sm <- sub$simd_ns_per_elem
  sp <- sub$speedup
  ci <- boot_median_ci(sp)
  wt <- suppressWarnings(wilcox.test(sc, sm, paired = TRUE, exact = FALSE))
  rows[[k]] <- data.frame(
    dtype = dt,
    fn = fn,
    reps = nrow(sub),
    n = sub$n[1],
    scalar_median_ns = median(sc),
    scalar_iqr_ns = IQR(sc),
    simd_median_ns = median(sm),
    simd_iqr_ns = IQR(sm),
    speedup_median = median(sp),
    speedup_ci_lo = ci[1],
    speedup_ci_hi = ci[2],
    wilcox_p = wt$p.value,
    stringsAsFactors = FALSE
  )
}
summary_df <- do.call(rbind, rows)
names(summary_df)[names(summary_df) == "fn"] <- "function"

summary_path <- file.path(out_dir, "data", "math-simd-summary.tsv")
write.table(summary_df, file = summary_path, sep = "\t", quote = FALSE, row.names = FALSE)

# Pure black-and-white SVG helper via svglite when available, else base R svg()
open_svg <- function(path, width_in, height_in) {
  if (requireNamespace("svglite", quietly = TRUE)) {
    svglite::svglite(filename = path, width = width_in, height = height_in, bg = "#ffffff", system_fonts = list(mono = "monospace"))
  } else {
    svg(filename = path, width = width_in, height = height_in, bg = "#ffffff", family = "mono")
  }
}

# Horizontal dot plot of median speedup with 95% bootstrap CI on a log10 x-axis
plot_speedup <- function(sub_df, dtype_label, path) {
  sub_df <- sub_df[order(sub_df$speedup_median), , drop = FALSE]
  m <- nrow(sub_df)
  h_in <- max(3.6, 0.30 * m + 1.35)
  open_svg(path, width_in = 7.4, height_in = h_in)
  on.exit(dev.off(), add = TRUE)

  par(
    family = "mono",
    bg = "#ffffff",
    fg = "#000000",
    col = "#000000",
    col.axis = "#000000",
    col.lab = "#000000",
    col.main = "#000000",
    mar = c(4.0, 9.8, 2.2, 4.6),
    tcl = -0.35,
    las = 1,
    cex.axis = 0.85,
    cex.lab = 0.90,
    cex.main = 0.95
  )

  xmin <- min(0.75, min(sub_df$speedup_ci_lo) * 0.88)
  xmax <- max(2.0, max(sub_df$speedup_ci_hi) * 1.45)
  y <- seq_len(m)

  plot(
    NA,
    xlim = c(xmin, xmax),
    ylim = c(0.4, m + 0.6),
    log = "x",
    xaxt = "n",
    yaxt = "n",
    xlab = "median speedup over scalar (x, log scale; 95% bootstrap CI)",
    ylab = "",
    main = paste0("trame::math::", dtype_label, " SIMD speedup (bit-exact)"),
    bty = "n"
  )

  # Honest log ticks
  cand_ticks <- c(0.5, 1, 2, 5, 10, 20, 50, 100, 200, 500)
  ticks <- cand_ticks[cand_ticks >= xmin & cand_ticks <= xmax]
  axis(1, at = ticks, labels = paste0(ticks, "x"), col = "#000000", lwd = 1)
  axis(2, at = y, labels = sub_df[["function"]], tick = FALSE, line = -0.3)

  # Parity reference line labeled along the line
  abline(v = 1.0, lty = 2, lwd = 1, col = "#000000")
  text(1.0, m + 0.45, labels = "1.0x parity", pos = 4, cex = 0.75, col = "#000000")

  # CI segments + caps + open circle medians + 2-sig-fig labels
  segments(sub_df$speedup_ci_lo, y, sub_df$speedup_ci_hi, y, lwd = 1.4, col = "#000000")
  cap <- 0.16
  segments(sub_df$speedup_ci_lo, y - cap, sub_df$speedup_ci_lo, y + cap, lwd = 1.1, col = "#000000")
  segments(sub_df$speedup_ci_hi, y - cap, sub_df$speedup_ci_hi, y + cap, lwd = 1.1, col = "#000000")
  points(sub_df$speedup_median, y, pch = 21, bg = "#ffffff", col = "#000000", lwd = 1.4, cex = 1.0)

  labels_txt <- paste0(vapply(sub_df$speedup_median, sig2, character(1)), "x")
  text(sub_df$speedup_ci_hi, y, labels = paste0(" ", labels_txt), pos = 4, cex = 0.80, xpd = NA, col = "#000000")
}

# Paired scalar vs SIMD median latency dumbbell dot plot (both f64 and f32)
plot_latency <- function(all_df, path) {
  all_df$label <- paste0(all_df$dtype, "::", all_df[["function"]])
  all_df <- all_df[order(all_df$dtype, all_df$scalar_median_ns), , drop = FALSE]
  m <- nrow(all_df)
  h_in <- max(5.2, 0.25 * m + 1.55)
  open_svg(path, width_in = 7.6, height_in = h_in)
  on.exit(dev.off(), add = TRUE)

  par(
    family = "mono",
    bg = "#ffffff",
    fg = "#000000",
    col = "#000000",
    col.axis = "#000000",
    col.lab = "#000000",
    col.main = "#000000",
    mar = c(4.0, 12.2, 2.4, 2.5),
    tcl = -0.35,
    las = 1,
    cex.axis = 0.80,
    cex.lab = 0.88,
    cex.main = 0.94
  )

  xmin <- min(c(all_df$scalar_median_ns, all_df$simd_median_ns)) * 0.8
  xmax <- max(c(all_df$scalar_median_ns, all_df$simd_median_ns)) * 1.35
  y <- seq_len(m)

  plot(
    NA,
    xlim = c(xmin, xmax),
    ylim = c(0.4, m + 0.8),
    log = "x",
    xaxt = "n",
    yaxt = "n",
    xlab = "median time per element (ns/elem, log scale; lower is faster)",
    ylab = "",
    main = "trame::math scalar vs SIMD median latency",
    bty = "n"
  )

  cand_ticks <- c(0.1, 0.2, 0.5, 1, 2, 5, 10, 20, 50, 100, 200, 500)
  ticks <- cand_ticks[cand_ticks >= xmin & cand_ticks <= xmax]
  axis(1, at = ticks, labels = paste0(ticks, " ns"), col = "#000000", lwd = 1)
  axis(2, at = y, labels = all_df$label, tick = FALSE, line = -0.3)

  # Separate f32 and f64 groups with one crisp horizontal rule
  n_f32 <- sum(all_df$dtype == "f32")
  if (n_f32 > 0L && n_f32 < m) {
    abline(h = n_f32 + 0.5, lty = 3, lwd = 0.9, col = "#000000")
  }

  segments(all_df$simd_median_ns, y, all_df$scalar_median_ns, y, lwd = 1.2, col = "#000000")
  points(all_df$scalar_median_ns, y, pch = 21, bg = "#ffffff", col = "#000000", lwd = 1.3, cex = 0.95)
  points(all_df$simd_median_ns, y, pch = 15, col = "#000000", cex = 0.85)

  legend(
    "bottomright",
    legend = c("scalar median", "SIMD median"),
    pch = c(21, 15),
    pt.bg = c("#ffffff", "#000000"),
    col = "#000000",
    bg = "#ffffff",
    box.col = "#000000",
    cex = 0.80
  )
}

fig_f64 <- file.path(out_dir, "figures", "math-simd-speedup-f64.svg")
fig_f32 <- file.path(out_dir, "figures", "math-simd-speedup-f32.svg")
fig_lat <- file.path(out_dir, "figures", "math-simd-latency.svg")

plot_speedup(summary_df[summary_df$dtype == "f64", , drop = FALSE], "f64", fig_f64)
plot_speedup(summary_df[summary_df$dtype == "f32", , drop = FALSE], "f32", fig_f32)
plot_latency(summary_df, fig_lat)

# Enforce pure black-and-white on all generated SVGs (no color, no grey, no gradient)
check_bw_svg <- function(path) {
  txt <- paste(readLines(path, warn = FALSE), collapse = "\n")
  hexes <- unique(tolower(unlist(regmatches(txt, gregexpr("#[0-9a-fA-F]{3,8}\\b", txt)))))
  bad_hex <- setdiff(hexes, c("#000", "#000000", "#fff", "#ffffff"))
  if (length(bad_hex) > 0L) {
    stop(sprintf("%s contains non-B&W hex colors: %s", path, paste(bad_hex, collapse = ", ")))
  }
  rgbs <- unique(tolower(unlist(regmatches(txt, gregexpr("rgb\\([^)]+\\)", txt)))))
  bad_rgb <- setdiff(rgbs, c("rgb(0,0,0)", "rgb(0, 0, 0)", "rgb(0%,0%,0%)", "rgb(0%, 0%, 0%)", "rgb(255,255,255)", "rgb(255, 255, 255)", "rgb(100%,100%,100%)", "rgb(100%, 100%, 100%)"))
  if (length(bad_rgb) > 0L) {
    stop(sprintf("%s contains non-B&W rgb colors: %s", path, paste(bad_rgb, collapse = ", ")))
  }
  if (grepl("linearGradient|radialGradient|<image", txt, ignore.case = TRUE)) {
    stop(sprintf("%s contains forbidden gradient or raster image", path))
  }
}
check_bw_svg(fig_f64)
check_bw_svg(fig_f32)
check_bw_svg(fig_lat)

# Build Markdown report (terse, declarative, GitHub-rendered SVGs, exact provenance)
md_table <- function(sub_df) {
  sub_df <- sub_df[order(-sub_df$speedup_median), , drop = FALSE]
  lines <- c(
    "| function | scalar median (IQR) ns/elem | SIMD median (IQR) ns/elem | speedup median [95% CI] | Wilcoxon p |",
    "|---|---:|---:|---:|---:|"
  )
  for (i in seq_len(nrow(sub_df))) {
    r <- sub_df[i, ]
    lines <- c(
      lines,
      sprintf(
        "| `%s` | %.3f (%.3f) | %.3f (%.3f) | **%.2fx** [%.2fx, %.2fx] | %s |",
        r[["function"]],
        r$scalar_median_ns,
        r$scalar_iqr_ns,
        r$simd_median_ns,
        r$simd_iqr_ns,
        r$speedup_median,
        r$speedup_ci_lo,
        r$speedup_ci_hi,
        fmt_p(r$wilcox_p)
      )
    )
  }
  lines
}

f64_sub <- summary_df[summary_df$dtype == "f64", , drop = FALSE]
f32_sub <- summary_df[summary_df$dtype == "f32", , drop = FALSE]

md_lines <- c(
  "# SIMD math benchmarks",
  "",
  "Bit-identical SIMD slice throughput (`trame::math::{f64,f32}::*_slice`) measured against scalar element loops.",
  "Every function passes bit-for-bit equality (`.to_bits()`) against scalar on random inputs and IEEE edge cases before timing.",
  "",
  "## Provenance",
  "",
  sprintf("- CPU: `%s`", get_meta("cpu")),
  sprintf("- Compiler: `%s`", get_meta("rustc")),
  sprintf("- Target / lane feature: `%s`, `%s`", get_meta("target"), get_meta("lanes")),
  sprintf("- Sample size: `N = %s` elements, `R = %s` paired repetitions (`warmups = %s`, alternating order per repetition), RNG seed `%s`", get_meta("n"), get_meta("reps"), get_meta("warmups"), get_meta("seed")),
  sprintf("- Statistical analysis: `check/math/analyze.R` (`%s`), percentile bootstrap 95%% CI (`B = %d`, seed `%d`), paired two-sided Wilcoxon signed-rank test", R.version.string, BOOT_B, BOOT_SEED),
  "- Raw data: [`data/math-simd.tsv`](data/math-simd.tsv) · Summary: [`data/math-simd-summary.tsv`](data/math-simd-summary.tsv)",
  "- Reproduce: `nix run .#bench-simd` (verified in CI by `nix build .#checks.x86_64-linux.simd-math`)",
  "",
  "## f64 slice speedup",
  "",
  "![trame::math::f64 SIMD speedup](figures/math-simd-speedup-f64.svg)",
  "",
  "*Figure 1 (measured).* Median paired speedup with 95% bootstrap confidence intervals across all 15 `trame::math::f64::*_slice` functions (`lanes-avx2` vs scalar, log scale, sorted by speedup).",
  "",
  md_table(f64_sub),
  "",
  "## f32 slice speedup",
  "",
  "![trame::math::f32 SIMD speedup](figures/math-simd-speedup-f32.svg)",
  "",
  "*Figure 2 (measured).* Median paired speedup with 95% bootstrap confidence intervals across all 15 `trame::math::f32::*_slice` functions (`lanes-avx2` vs scalar, log scale, sorted by speedup).",
  "",
  md_table(f32_sub),
  "",
  "## Scalar vs SIMD latency",
  "",
  "![trame::math scalar vs SIMD latency](figures/math-simd-latency.svg)",
  "",
  "*Figure 3 (measured).* Paired median time per element (`ns/elem`, log scale; open circle = scalar, filled square = SIMD) for both `f32` and `f64` slice functions."
)

writeLines(md_lines, con = file.path(out_dir, "simd.md"))
cat(sprintf("analyze.R: wrote %d summary rows, 3 pure B&W SVGs, and %s\n", nrow(summary_df), file.path(out_dir, "simd.md")))
