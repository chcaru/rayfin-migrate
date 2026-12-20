# rayfin-migrate: the statistics of the copy just staged, in the staging session (generated; do
# not edit in Fabric).
#
# The staging notebook runs this cell last, when the caller asked for statistics. The cells
# above it are: CONFIG (the staging plan, with RFM_NO_MAIN set so that no program runs on its
# own), stage.py, `RFM_STAGE_RESULT = main(CONFIG)` and STATS_CONFIG (the statistics plan, the
# same configuration the separate statistics notebook receives), then stats.py. The cells
# share one namespace and stats.py redefines names stage.py defines (main, fs, utc_now,
# write_result, ...): that is safe only because nothing of staging runs after the staging call.
#
# What is counted is stats.py's to decide (config_from_staging): this cell hands it the staging
# result staging just wrote, where the separate notebook reads the same document from the
# lakehouse. The statistics program key covers this cell as well as stats.py.
#
# A failed staging raises in its own cell, so this cell never runs on a failed copy. A failure
# here never fails the job: stats.py records the run as failed in the document, and the
# pipeline then computes the statistics with the separate notebook, as it does for a copy staged
# before this cell existed.


def after_staging(plan, result):
    try:
        main(config_from_staging(plan, result))  # noqa: F821 (stats.py's)
        return True
    except Exception as error:
        print("rayfin-migrate: the statistics in the staging session failed (%s: %s); the "
              "pipeline computes them with the separate notebook" % (type(error).__name__, error))
        return False


after_staging(STATS_CONFIG, RFM_STAGE_RESULT)  # noqa: F821
