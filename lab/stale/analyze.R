#!/usr/bin/env Rscript
# Statistical summary and pure black-and-white figures for the slow-unit sweep (lab/stale/REPORT.md).
#
# Reads the two raw files of lab/stale/run.sh and writes:
#   <out>/datA/slow_pipe-summary.tsv, <out>/data/slow_iter-summary.tsv   (medians over repetitions)
#   <out>/figures/pipe.svg, <out>/figures/iter.svg
#
# The numbers on a figure are medians over the repetitions of one point; the spread is in the summary
# file. Graphics are pure black (#000000) on pure white (#ffffff) through base R's svg() device:
# series differ by line style, never by colour, and there is no fill but white.
#
# Usage: Rscript lab/stale/analyze.R --pipe data/slow_pipe.tsv --iter data/slow_iter.tsv --out-dir lab/stale

args <- commandArgs(trailingOnly = TRUE)
pipe_path <- NULL
iter_path <- NULL
out_dir <- NULL
i <- 1L
while (i <= length(args)) {
  if (args[i] == "--pipe" && i < length(args)) {
    pipe_path <- args[i + 1L]; i <- i + 2L
  } else if (args[i] == "--iter" && i < length(args)) {
    iter_path <- args[i + 1L]; i <- i + 2L
  } else if (args[i] == "--out-dir" && i < length(args)) {
    out_dir <- args[i + 1L]; i <- i + 2L
  } else {
    stop("usage: analyze.R --pipe PIPE.tsv --iter ITER.tsv --out-dir DIR")
  }
}
if (is.null(pipe_path) || is.null(iter_path) || is.null(out_dir)) {
  stop("usage: analyze.R --pipe PIPE.tsv --iter ITER.tsv --out-dir DIR")
}
dir.create(file.path(out_dir, "data"), recursive = TRUE, showWarnings = FALSE)
dir.create(file.path(out_dir, "figures"), recursive = TRUE, showWarnings = FALSE)

# A raw file: its `# key: value` provenance, then the header line, then the rows.
read_raw <- function(path) {
  lines <- readLines(path, warn = FALSE)
  meta <- list()
  for (ln in grep("^# ", lines, value = TRUE)) {
    key <- sub("^# ([^:]+):.*$", "\\1", ln)
    val <- sub("^# [^:]+: ?", "", ln)
    meta[[key]] <- val
  }
  body <- lines[!grepl("^#", lines)]
  read.delim(text = body, sep = "\t", check.names = FALSE)
}
pipe <- read_raw(pipe_path)
iter <- read_raw(iter_path)

# Medians over the repetitions of one point, and the count of repetitions behind them.
med <- function(x) if (length(x) == 0) NA_real_ else median(x)
spread <- function(x) if (length(x) == 0) NA_real_ else max(x) - min(x)
# The rows of one point: the interaction of the `by` columns, taken as one key, since `split` on a
# data.frame takes one factor at a time.
agg <- function(df, by, cols) {
  key <- do.call(paste, c(df[by], sep = "\r"))
  out <- do.call(rbind, lapply(split(seq_len(nrow(df)), key), function(idx) {
    g <- df[idx, , drop = FALSE]
    row <- as.data.frame(lapply(g[cols], med), check.names = FALSE)
    row$reps <- nrow(g)
    cbind(g[1, by, drop = FALSE], row)
  }))
  rownames(out) <- NULL
  out
}

# The pipe: throughput and delivery, per label, lossy and cap, against k.
pipe$lossy <- pipe$lossy == "true"
pipe$delivery <- pipe$sink / pipe$n
pipe$ok <- pipe$outcome == "none" & pipe$sink >= 0
p <- agg(pipe[pipe$ok, ], c("label", "k", "cap", "lossy"),
         c("throughput", "wall_s", "sink", "delivery", "gaps", "missing"))
p$throughput <- round(p$throughput, 1)
p$wall_s <- round(p$wall_s, 4)
p$delivery <- round(p$delivery, 4)
write.table(p, file.path(out_dir, "data", "slow_pipe-summary.tsv"),
            sep = "\t", quote = FALSE, row.names = FALSE)

# The slow unit's share: how many stages spun, and how much the slow one spun against the mean of the
# other three. A stage that idled is a stage whose `spins` is far below the slow one's.
capped <- apply(pipe[, c("sent0", "sent1", "sent2", "sent3")], 1, function(r) sum(r >= 0) > 0)
share <- data.frame()
if (any(capped)) {
  q <- pipe[pipe$ok, ]
  q$spins_slow <- q$spins1
  q$spins_fast <- rowMeans(q[, c("spins0", "spins2", "spins3")])
  q$spin_ratio <- q$spins_slow / q$spins_fast
  share <- agg(q, c("label", "k", "cap", "lossy"), c("spins_slow", "spins_fast", "spin_ratio"))
  share$spins_slow <- round(share$spins_slow, 0)
  share$spins_fast <- round(share$spins_fast, 0)
  share$spin_ratio <- round(share$spin_ratio, 2)
  write.table(share, file.path(out_dir, "data", "slow_pipe-share.tsv"),
              sep = "\t", quote = FALSE, row.names = FALSE)
}

# The iteration: convergence, wall time and the staleness of the blocks a sweep used.
iter$ok <- iter$outcome == "none" & iter$conv_iter >= 0 & iter$final_max_err < 1e-10
it <- agg(iter[iter$ok, ], c("label", "k"),
          c("conv_s", "wall_s", "conv_iter", "final_max_err", "iters", "p990", "p991", "p992", "p993", "mean1", "max1"))
it$p99_slow <- as.numeric(it$p991)
it$conv_s <- signif(it$conv_s, 3)
it$wall_s <- signif(it$wall_s, 3)
it$final_max_err <- signif(it$final_max_err, 3)
write.table(it, file.path(out_dir, "data", "slow_iter-summary.tsv"),
            sep = "\t", quote = FALSE, row.names = FALSE)

# --- figures -----------------------------------------------------------------------------------
# Base R's svg() device, family monospace, black on white: no colour anywhere.
open_svg <- function(path, w, h) {
  svg(filename = path, width = w, height = h, bg = "#ffffff", family = "mono", pointsize = 9)
}
lty_for <- c("1" = "solid", "8" = "22", "64" = "42") # dash patterns, not colours
pch_for <- c("1" = 1, "8" = 2, "64" = 0)
labels_of <- function(p) unique(p$label)

# pipe.svg: the price of a slow unit on a lossless route, and what a lossy route does instead. The left
# panel is the wall time of the whole run against k, one line per route capacity: the chain runs at the
# slow stage's rate, so a k-fold slower stage is a k-fold longer run. The right panel is what a lossy
# route delivered: the fast stages run on, the slow stage's inbox is overwritten before it looks, and
# less and less of the stream arrives while the run itself stays short.
open_svg(file.path(out_dir, "figures", "pipe.svg"), 7.4, 3.2)
par(mfrow = c(1, 2), mar = c(3.6, 3.9, 2.2, 0.6), mgp = c(2.3, 0.6, 0), las = 1, lwd = 0.8)
lab0 <- p[p$label == labels_of(p)[1], ]
ks <- sort(unique(lab0$k))
caps <- sort(unique(lab0$cap))
for (ls in c(FALSE, TRUE)) {
  sub <- lab0[lab0$lossy == ls, ]
  what <- if (ls) "delivery" else "wall_s"
  plot(NA, xlim = range(ks), ylim = c(0, max(sub[[what]], na.rm = TRUE) * 1.12), log = "x", axes = FALSE,
       xlab = "slow unit's work multiple k",
       ylab = if (ls) "tokens delivered / N" else "wall time of the run (s)",
       main = if (ls) "lossy: what arrived" else "lossless: the price")
  axis(1, at = ks, labels = ks); axis(2); box()
  for (cap in caps) {
    s <- sub[sub$cap == cap, ]
    s <- s[order(s$k), ]
    lines(s$k, s[[what]], lty = lty_for[as.character(cap)], pch = pch_for[as.character(cap)], type = "b")
  }
  legend("topleft", legend = paste("cap", caps), lty = unname(lty_for[as.character(caps)]),
         pch = unname(pch_for[as.character(caps)]), bty = "n", cex = 0.8)
  if (!ls) {
    base <- sub$wall_s[sub$cap == 8 & sub$k == ks[1]]
    lines(ks, base * ks, lty = "13")
    text(ks[2], base * ks[2] * 1.5, "k x", cex = 0.75, adj = c(0, 0))
  }
}
dev.off()

# iter.svg: convergence time against k with the k-fold bound, and the p99 staleness of the blocks a
# sweep used. At k = 1 there is no slow unit and the blocks are a few sweeps old; at k = 16 the fast
# workers run hundreds of sweeps past the slow one.
lab0 <- it[it$label == labels_of(it)[1], ]
open_svg(file.path(out_dir, "figures", "iter.svg"), 7.4, 3.2)
par(mfrow = c(1, 2), mar = c(3.6, 4.2, 2.2, 0.6), mgp = c(2.3, 0.6, 0), las = 1, lwd = 0.8)
ks <- sort(unique(lab0$k))
plot(NA, xlim = range(ks), ylim = c(0, max(lab0$conv_s) * 1.15), log = "x", axes = FALSE,
     xlab = "slow unit's work multiple k", ylab = "s to max |x - x*| < 1e-10", main = "convergence time")
axis(1, at = ks, labels = ks); axis(2); box()
s <- lab0[order(lab0$k), ]
lines(s$k, s$conv_s, type = "b", pch = 1)
lines(ks, s$conv_s[1] * ks, lty = "13")
text(ks[2], s$conv_s[1] * ks[2] * 1.6, "k x", cex = 0.75, adj = c(0, 0))
plot(NA, xlim = range(ks), ylim = c(0, max(1, max(lab0$p99_slow)) * 1.15), log = "x", axes = FALSE,
     xlab = "slow unit's work multiple k", ylab = "p99 block age, sweeps", main = "staleness of the blocks used")
axis(1, at = ks, labels = ks); axis(2); box()
lines(s$k, s$p99_slow, type = "b", pch = 1)
dev.off()

# Base R's svg() writes colours as percentages; the tree's figures are pure black on pure white, in
# hex, so the two forms become the hex ones, and anything else a device wrote is refused.
bw <- function(path) {
  s <- readLines(path, warn = FALSE)
  s <- gsub("rgb(0%, 0%, 0%)", "#000000", s, fixed = TRUE)
  s <- gsub("rgb(100%, 100%, 100%)", "#ffffff", s, fixed = TRUE)
  bad <- unique(regmatches(s, gregexpr("rgb\\([^)]*\\)", s))[[1]])
  if (length(bad) > 0 && any(nzchar(bad))) {
    stop(paste("a colour that is neither #000000 nor #ffffff:", paste(unique(bad[nzchar(bad)]), collapse = ", ")))
  }
  writeLines(s, path)
}
bw(file.path(out_dir, "figures", "pipe.svg"))
bw(file.path(out_dir, "figures", "iter.svg"))

cat("analyze.R: wrote", file.path(out_dir, "data", "slow_pipe-summary.tsv"),
    file.path(out_dir, "data", "slow_iter-summary.tsv"),
    file.path(out_dir, "data", "slow_pipe-share.tsv"),
    file.path(out_dir, "figures", "pipe.svg"), file.path(out_dir, "figures", "iter.svg"), "\n")
