#!/usr/bin/env Rscript
# Statistical scaling-law analysis for distributed trame applications (ttrans vs PyTorch,
# tinet interaction nets, slow_pipe, slow_iter) over multi-node Grid'5000 measurements.
#
# Fits Amdahl's Law S(H) = 1 / (s + (1 - s)/H) and Gunther's Universal Scalability Law
# S(H) = H / (1 + alpha*(H - 1) + beta*H*(H - 1)), computes medians + 95% bootstrap CIs
# (B = 2000, seed = 20261128), paired Wilcoxon tests, and writes pure black-and-white SVGs
# (#000000 and #ffffff only).

suppressPackageStartupMessages({
  library(svglite)
})

args <- commandArgs(trailingOnly = TRUE)
data_dir <- if (length(args) >= 1) args[1] else "lab/scaling/data"
out_dir  <- if (length(args) >= 2) args[2] else "lab/scaling"
fig_dir  <- file.path(out_dir, "figures")
dir.create(fig_dir, recursive = TRUE, showWarnings = FALSE)

set.seed(20261128)
B_BOOT <- 2000L

boot_ci <- function(x, stat = median, B = B_BOOT) {
  x <- x[is.finite(x)]
  if (length(x) == 0) return(c(est = NA_real_, lo = NA_real_, hi = NA_real_))
  est <- stat(x)
  if (length(x) == 1) return(c(est = est, lo = est, hi = est))
  bs <- replicate(B, stat(sample(x, length(x), replace = TRUE)))
  qs <- quantile(bs, c(0.025, 0.975), names = FALSE)
  c(est = est, lo = qs[1], hi = qs[2])
}

fit_amdahl <- function(H, S) {
  obj <- function(s) {
    pred <- 1 / (s + (1 - s) / H)
    sum((S - pred)^2)
  }
  opt <- optimize(obj, interval = c(0, 1))
  s <- opt$minimum
  pred <- 1 / (s + (1 - s) / H)
  ss_res <- sum((S - pred)^2)
  ss_tot <- sum((S - mean(S))^2)
  r2 <- if (ss_tot > 0) 1 - ss_res / ss_tot else NA_real_
  list(s = s, smax = if (s > 1e-9) 1 / s else Inf, max_resid = max(abs(S - pred)), r2 = r2, pred = pred)
}

fit_usl <- function(H, S) {
  # Gunther USL: S(H) = H / (1 + alpha*(H-1) + beta*H*(H-1)), alpha >= 0, beta >= 0
  obj <- function(par) {
    a <- par[1]; b <- par[2]
    pred <- H / (1 + a * (H - 1) + b * H * (H - 1))
    sum((S - pred)^2)
  }
  best <- list(value = Inf, par = c(0, 0))
  for (a0 in c(0.0, 0.05, 0.2, 0.5)) {
    for (b0 in c(0.0, 0.01, 0.05, 0.2)) {
      res <- optim(c(a0, b0), obj, method = "L-BFGS-B", lower = c(0, 0), upper = c(10, 10))
      if (res$value < best$value) best <- res
    }
  }
  a <- best$par[1]; b <- best$par[2]
  pred <- H / (1 + a * (H - 1) + b * H * (H - 1))
  h_peak <- if (b > 1e-9 && a < 1) sqrt((1 - a) / b) else if (a >= 1) 1 else Inf
  ss_res <- sum((S - pred)^2)
  ss_tot <- sum((S - mean(S))^2)
  r2 <- if (ss_tot > 0) 1 - ss_res / ss_tot else NA_real_
  list(alpha = a, beta = b, h_peak = h_peak, max_resid = max(abs(S - pred)), r2 = r2, pred = pred)
}

check_bw_svg <- function(path) {
  txt <- paste(readLines(path, warn = FALSE), collapse = "\n")
  hexes <- unique(tolower(unlist(regmatches(txt, gregexpr("#[0-9a-fA-F]{6}", txt)))))
  bad <- setdiff(hexes, c("#000000", "#ffffff"))
  if (length(bad) > 0) stop(sprintf("SVG %s contains non-B&W colors: %s", path, paste(bad, collapse = ", ")))
}

read_tsv <- function(path) {
  read.delim(path, comment.char = "#", stringsAsFactors = FALSE)
}

fits_rows <- list()
add_fit <- function(app, series, H, S, amd, usl) {
  fits_rows[[length(fits_rows) + 1]] <<- data.frame(
    app = app, series = series,
    H_points = paste(H, collapse = ","),
    S_obs = paste(sprintf("%.3f", S), collapse = ","),
    amdahl_s = sprintf("%.4f", amd$s),
    amdahl_smax = if (is.finite(amd$smax)) sprintf("%.2f", amd$smax) else "Inf",
    amdahl_max_resid = sprintf("%.4f", amd$max_resid),
    usl_alpha = sprintf("%.4f", usl$alpha),
    usl_beta = sprintf("%.4f", usl$beta),
    usl_h_peak = if (is.finite(usl$h_peak)) sprintf("%.2f", usl$h_peak) else "Inf",
    usl_max_resid = sprintf("%.4f", usl$max_resid),
    stringsAsFactors = FALSE
  )
}

# ==============================================================================
# 1. ttrans vs PyTorch strong scaling
# ==============================================================================
ttrans_path <- file.path(data_dir, "ttrans_scale.tsv")
if (file.exists(ttrans_path)) {
  df <- read_tsv(ttrans_path)
  df <- df[is.finite(df$wall_s) & df$wall_s > 0, ]
  runtimes <- unique(df$runtime)
  sum_rows <- list()
  for (rt in runtimes) {
    sub <- df[df$runtime == rt, ]
    t1 <- median(sub$wall_s[sub$nodes == 1])
    hs <- sort(unique(sub$nodes))
    S_vec <- numeric(length(hs))
    for (idx in seq_along(hs)) {
      h <- hs[idx]
      s <- sub[sub$nodes == h, ]
      wci <- boot_ci(s$wall_s)
      tci <- boot_ci(s$tokens_per_sec)
      sci <- boot_ci(t1 / s$wall_s)
      S_vec[idx] <- sci["est"]
      sum_rows[[length(sum_rows) + 1]] <- data.frame(
        runtime = rt, nodes = h, reps = nrow(s),
        wall_med = wci["est"], wall_lo = wci["lo"], wall_hi = wci["hi"],
        toks_med = tci["est"], toks_lo = tci["lo"], toks_hi = tci["hi"],
        speedup = sci["est"], sp_lo = sci["lo"], sp_hi = sci["hi"],
        efficiency = sci["est"] / h,
        final_loss = median(s$final_loss),
        stringsAsFactors = FALSE
      )
    }
    if (length(hs) >= 2) {
      add_fit("ttrans", rt, hs, S_vec, fit_amdahl(hs, S_vec), fit_usl(hs, S_vec))
    }
  }
  ttrans_sum <- do.call(rbind, sum_rows)
  write.table(ttrans_sum, file.path(data_dir, "ttrans_summary.tsv"), sep = "\t", row.names = FALSE, quote = FALSE)

  svg_path <- file.path(fig_dir, "ttrans-scaling.svg")
  svglite(svg_path, width = 9.0, height = 4.0, bg = "#ffffff")
  par(mfrow = c(1, 2), mar = c(4.2, 4.4, 2.5, 1.0), family = "mono", fg = "#000000", col.axis = "#000000", col.lab = "#000000", col.main = "#000000")

  pchs <- c(15, 0, 17, 2, 16)
  ltys <- c(1, 2, 3, 4, 5)
  hs_all <- sort(unique(ttrans_sum$nodes))
  ymax_s <- max(c(hs_all, ttrans_sum$sp_hi), na.rm = TRUE) * 1.1
  plot(NA, xlim = range(hs_all), ylim = c(0, ymax_s), xaxt = "n",
       xlab = "Nodes (H)", ylab = "Strong speedup S(H) = T(1)/T(H)", main = "ttrans strong scaling vs USL fit")
  axis(1, at = hs_all)
  lines(hs_all, hs_all, lty = 3, lwd = 1)
  h_grid <- seq(min(hs_all), max(hs_all), length.out = 100)
  for (i in seq_along(runtimes)) {
    rt <- runtimes[i]
    s <- ttrans_sum[ttrans_sum$runtime == rt, ]
    s <- s[order(s$nodes), ]
    if (nrow(s) >= 2) {
      usl <- fit_usl(s$nodes, s$speedup)
      lines(h_grid, h_grid / (1 + usl$alpha * (h_grid - 1) + usl$beta * h_grid * (h_grid - 1)), lty = ltys[i], lwd = 1.4)
    }
    arrows(s$nodes, s$sp_lo, s$nodes, s$sp_hi, angle = 90, code = 3, length = 0.04, lwd = 1)
    points(s$nodes, s$speedup, pch = pchs[i], bg = "#ffffff", cex = 1.1)
  }
  legend("topleft", legend = c(runtimes, "ideal linear"), pch = c(pchs[seq_along(runtimes)], NA),
         lty = c(ltys[seq_along(runtimes)], 3), bty = "o", bg = "#ffffff", cex = 0.78)

  ymax_t <- max(ttrans_sum$toks_hi, na.rm = TRUE) * 1.15
  plot(NA, xlim = range(hs_all), ylim = c(0, ymax_t), xaxt = "n",
       xlab = "Nodes (H)", ylab = "Throughput (tokens/s)", main = "ttrans absolute throughput")
  axis(1, at = hs_all)
  for (i in seq_along(runtimes)) {
    rt <- runtimes[i]
    s <- ttrans_sum[ttrans_sum$runtime == rt, ]
    s <- s[order(s$nodes), ]
    lines(s$nodes, s$toks_med, lty = ltys[i], lwd = 1.4)
    arrows(s$nodes, s$toks_lo, s$nodes, s$toks_hi, angle = 90, code = 3, length = 0.04, lwd = 1)
    points(s$nodes, s$toks_med, pch = pchs[i], bg = "#ffffff", cex = 1.1)
  }
  legend("topleft", legend = runtimes, pch = pchs[seq_along(runtimes)],
         lty = ltys[seq_along(runtimes)], bty = "o", bg = "#ffffff", cex = 0.78)
  dev.off()
  check_bw_svg(svg_path)
}

# ==============================================================================
# 2. tinet scaling (strong + weak)
# ==============================================================================
tinet_path <- file.path(data_dir, "tinet_scale.tsv")
if (file.exists(tinet_path)) {
  df <- read_tsv(tinet_path)
  df <- df[is.finite(df$wall_s) & df$wall_s > 0, ]
  modes <- unique(df$mode)
  sum_rows <- list()
  for (md in modes) {
    sub <- df[df$mode == md, ]
    hs <- sort(unique(sub$nodes))
    t1 <- median(sub$wall_s[sub$nodes == min(hs)])
    r1 <- median(sub$interactions_per_sec[sub$nodes == min(hs)])
    S_vec <- numeric(length(hs))
    for (idx in seq_along(hs)) {
      h <- hs[idx]
      s <- sub[sub$nodes == h, ]
      wci <- boot_ci(s$wall_s)
      rci <- boot_ci(s$interactions_per_sec)
      sci <- if (md == "strong") boot_ci(t1 / s$wall_s) else boot_ci(s$interactions_per_sec / r1)
      S_vec[idx] <- sci["est"]
      sum_rows[[length(sum_rows) + 1]] <- data.frame(
        mode = md, nodes = h, w_per_host = median(s$w_per_host), total_w = median(s$total_w),
        reps = nrow(s), interactions = median(s$interactions),
        wall_med = wci["est"], wall_lo = wci["lo"], wall_hi = wci["hi"],
        rate_med = rci["est"], rate_lo = rci["lo"], rate_hi = rci["hi"],
        speedup = sci["est"], sp_lo = sci["lo"], sp_hi = sci["hi"],
        efficiency = sci["est"] / h,
        stringsAsFactors = FALSE
      )
    }
    if (length(hs) >= 2) {
      add_fit("tinet", md, hs, S_vec, fit_amdahl(hs, S_vec), fit_usl(hs, S_vec))
    }
  }
  tinet_sum <- do.call(rbind, sum_rows)
  write.table(tinet_sum, file.path(data_dir, "tinet_summary.tsv"), sep = "\t", row.names = FALSE, quote = FALSE)

  svg_path <- file.path(fig_dir, "tinet-scaling.svg")
  svglite(svg_path, width = 9.0, height = 4.0, bg = "#ffffff")
  par(mfrow = c(1, 2), mar = c(4.2, 4.4, 2.5, 1.0), family = "mono", fg = "#000000", col.axis = "#000000", col.lab = "#000000", col.main = "#000000")
  hs_all <- sort(unique(tinet_sum$nodes))
  pchs <- c(15, 0, 17)
  ltys <- c(1, 2, 4)

  ymax_s <- max(c(1.2, tinet_sum$sp_hi), na.rm = TRUE) * 1.15
  plot(NA, xlim = range(hs_all), ylim = c(0, ymax_s), xaxt = "n",
       xlab = "Nodes (H)", ylab = "Relative rate / speedup S(H)", main = "tinet scaling vs USL fit")
  axis(1, at = hs_all)
  abline(h = 1, lty = 3)
  h_grid <- seq(min(hs_all), max(hs_all), length.out = 100)
  for (i in seq_along(modes)) {
    md <- modes[i]
    s <- tinet_sum[tinet_sum$mode == md, ]
    s <- s[order(s$nodes), ]
    if (nrow(s) >= 2) {
      usl <- fit_usl(s$nodes, s$speedup)
      lines(h_grid, h_grid / (1 + usl$alpha * (h_grid - 1) + usl$beta * h_grid * (h_grid - 1)), lty = ltys[i], lwd = 1.4)
    }
    arrows(s$nodes, s$sp_lo, s$nodes, s$sp_hi, angle = 90, code = 3, length = 0.04, lwd = 1)
    points(s$nodes, s$speedup, pch = pchs[i], bg = "#ffffff", cex = 1.1)
  }
  legend("topright", legend = modes, pch = pchs[seq_along(modes)], lty = ltys[seq_along(modes)], bty = "o", bg = "#ffffff", cex = 0.8)

  ymax_r <- max(tinet_sum$rate_hi, na.rm = TRUE) / 1e3 * 1.15
  plot(NA, xlim = range(hs_all), ylim = c(0, ymax_r), xaxt = "n",
       xlab = "Nodes (H)", ylab = "Throughput (k interactions/s)", main = "tinet interaction rate")
  axis(1, at = hs_all)
  for (i in seq_along(modes)) {
    md <- modes[i]
    s <- tinet_sum[tinet_sum$mode == md, ]
    s <- s[order(s$nodes), ]
    lines(s$nodes, s$rate_med / 1e3, lty = ltys[i], lwd = 1.4)
    arrows(s$nodes, s$rate_lo / 1e3, s$nodes, s$rate_hi / 1e3, angle = 90, code = 3, length = 0.04, lwd = 1)
    points(s$nodes, s$rate_med / 1e3, pch = pchs[i], bg = "#ffffff", cex = 1.1)
  }
  legend("topright", legend = modes, pch = pchs[seq_along(modes)], lty = ltys[seq_along(modes)], bty = "o", bg = "#ffffff", cex = 0.8)
  dev.off()
  check_bw_svg(svg_path)
}

# ==============================================================================
# 3. slow_pipe & slow_iter multi-node scaling
# ==============================================================================
slow_path <- file.path(data_dir, "slow_scale.tsv")
if (file.exists(slow_path)) {
  df <- read_tsv(slow_path)
  df <- df[is.finite(df$wall_s) & df$wall_s > 0, ]
  sum_rows <- list()
  for (pg in unique(df$program)) {
    for (kk in sort(unique(df$k[df$program == pg]))) {
      sub <- df[df$program == pg & df$k == kk, ]
      hs <- sort(unique(sub$nodes))
      for (h in hs) {
        s <- sub[sub$nodes == h, ]
        wci <- boot_ci(s$wall_s)
        mci <- boot_ci(s$metric)
        pci <- boot_ci(s$p99_staleness)
        sum_rows[[length(sum_rows) + 1]] <- data.frame(
          program = pg, k = kk, nodes = h, reps = nrow(s),
          wall_med = wci["est"], wall_lo = wci["lo"], wall_hi = wci["hi"],
          metric_med = mci["est"], metric_lo = mci["lo"], metric_hi = mci["hi"],
          p99_med = pci["est"], p99_lo = pci["lo"], p99_hi = pci["hi"],
          stringsAsFactors = FALSE
        )
      }
    }
  }
  slow_sum <- do.call(rbind, sum_rows)
  write.table(slow_sum, file.path(data_dir, "slow_summary.tsv"), sep = "\t", row.names = FALSE, quote = FALSE)

  svg_path <- file.path(fig_dir, "slow-multinode.svg")
  svglite(svg_path, width = 9.0, height = 4.0, bg = "#ffffff")
  par(mfrow = c(1, 2), mar = c(4.2, 4.4, 2.5, 1.0), family = "mono", fg = "#000000", col.axis = "#000000", col.lab = "#000000", col.main = "#000000")
  ks <- sort(unique(slow_sum$k))
  pchs <- c(15, 0, 17, 2)
  ltys <- c(1, 2, 3, 4)

  sp <- slow_sum[slow_sum$program == "slow_pipe", ]
  if (nrow(sp) > 0) {
    hs <- sort(unique(sp$nodes))
    plot(NA, xlim = range(hs), ylim = c(0, max(sp$metric_hi, na.rm = TRUE) * 1.15), xaxt = "n",
         xlab = "Nodes (H, 4 stages total)", ylab = "Throughput (tokens/s)", main = "slow_pipe lossless across H")
    axis(1, at = hs)
    for (i in seq_along(ks)) {
      s <- sp[sp$k == ks[i], ]; s <- s[order(s$nodes), ]
      lines(s$nodes, s$metric_med, lty = ltys[i], lwd = 1.4)
      arrows(s$nodes, s$metric_lo, s$nodes, s$metric_hi, angle = 90, code = 3, length = 0.04, lwd = 1)
      points(s$nodes, s$metric_med, pch = pchs[i], bg = "#ffffff", cex = 1.1)
    }
    legend("topright", legend = paste0("k=", ks), pch = pchs[seq_along(ks)], lty = ltys[seq_along(ks)], bty = "o", bg = "#ffffff", cex = 0.8)
  }

  si <- slow_sum[slow_sum$program == "slow_iter", ]
  if (nrow(si) > 0) {
    hs <- sort(unique(si$nodes))
    plot(NA, xlim = range(hs), ylim = c(0, max(si$p99_hi, na.rm = TRUE) * 1.15 + 1), xaxt = "n",
         xlab = "Nodes (H, 4 solvers total)", ylab = "p99 block age (sweeps)", main = "slow_iter staleness across H")
    axis(1, at = hs)
    for (i in seq_along(ks)) {
      s <- si[si$k == ks[i], ]; s <- s[order(s$nodes), ]
      lines(s$nodes, s$p99_med, lty = ltys[i], lwd = 1.4)
      arrows(s$nodes, s$p99_lo, s$nodes, s$p99_hi, angle = 90, code = 3, length = 0.04, lwd = 1)
      points(s$nodes, s$p99_med, pch = pchs[i], bg = "#ffffff", cex = 1.1)
    }
    legend("topleft", legend = paste0("k=", ks), pch = pchs[seq_along(ks)], lty = ltys[seq_along(ks)], bty = "o", bg = "#ffffff", cex = 0.8)
  }
  dev.off()
  check_bw_svg(svg_path)
}

if (length(fits_rows) > 0) {
  fits_df <- do.call(rbind, fits_rows)
  write.table(fits_df, file.path(data_dir, "scaling_fits.tsv"), sep = "\t", row.names = FALSE, quote = FALSE)
  print(fits_df, row.names = FALSE)
}
cat("analyze.R: done\n")
