//! Options of the planner, and the deliberate violations the value gate is checked against.

/// Options of the planner.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlanOptions {
    /// A deliberate violation of one rule, for checking that the value gate catches it. Never
    /// set when migrating.
    pub deviation: Option<Deviation>,
    /// The reading of Tableau's clock the plan is made under: what `TODAY()` and `NOW()`
    /// return. Without one, a worksheet that reads the clock blocks (`clock:asOf`); the planner
    /// never reads the system clock, so that a plan is a function of its inputs.
    pub clock: Option<Clock>,
    /// How many groups a query can group by on the capacity the app runs on
    /// (`groupingMembers`).
    pub grouping: GroupingLimits,
    /// Which staged columns the model holds beyond those planned queries read, as hidden
    /// finishing columns ([`rfm_ir::plan::ModelColumn::finishing`]).
    pub finishing: FinishingColumns,
}

/// Which staged columns the model holds that no planned query reads (`--finishing-columns`):
/// hidden copies, so that a blocked worksheet can be finished by hand against the deployed
/// model. They change no planned query, no name a planned query reads and no row of a model
/// table; Direct Lake loads a column only when a query reads it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FinishingColumns {
    /// None: the model holds exactly what the planned queries read.
    None,
    /// Every staged column a blocked worksheet reads, in its staged table's model table (one
    /// is added for a staged table that has none).
    #[default]
    Blocked,
    /// Every staged column of every staged table of the workbook's data sources.
    All,
}

impl FinishingColumns {
    /// The switch's value as the command line spells it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Blocked => "blocked",
            Self::All => "all",
        }
    }

    /// The value the command line spells `text`.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "none" => Some(Self::None),
            "blocked" => Some(Self::Blocked),
            "all" => Some(Self::All),
            _ => None,
        }
    }
}

/// The size of a query's grouping a Fabric capacity answers, within budget and at all: a
/// property of the capacity the semantic model runs on, like its per-query memory. The defaults
/// are what is measured (`docs/performance.md`, "Grouping members"); the F32 and larger
/// capacities are not measured, and hold the same defaults until they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupingLimits {
    /// The most groups a query is measured within budget at. Above it the plan warns
    /// (`groupingMembers`) and the worksheet stays planned: on an F8, every form over 100,000
    /// customers in 1M rows answers within 0.5 s over the request floor; over 1,000,000
    /// customers in 10M rows a plain grouping answers 0.3 s over it, and a rank, a quick table
    /// calculation or a sorted view 1.5 to 8.8 s over it.
    pub warn: u64,
    /// The fewest groups a query is measured to fail at for the per-query memory limit. At or
    /// above it the worksheet is refused (`groupingMembers`): on an F16, groupings by 10,000,000
    /// customers over 100M rows. Between [`Self::warn`] and this, nothing has failed and
    /// nothing is measured beyond 1,000,000 groups.
    pub refuse: u64,
}

impl GroupingLimits {
    /// The measured limits of an F8 or F16 capacity.
    pub const MEASURED: Self = Self {
        warn: 100_000,
        refuse: 10_000_000,
    };
}

impl Default for GroupingLimits {
    fn default() -> Self {
        Self::MEASURED
    }
}

impl PlanOptions {
    /// The reading the worksheets read: [`Self::clock`], a day early under
    /// [`Deviation::ClockOffByOneDay`].
    #[must_use]
    pub fn reading(&self) -> Option<Clock> {
        let shift = if self.deviation == Some(Deviation::ClockOffByOneDay) {
            -1
        } else {
            0
        };
        self.clock.map(|c| c.plus_days(shift))
    }

    /// These options with the clock set so that the worksheets read `reading`, in the time zone
    /// of the options' clock when they have one.
    #[must_use]
    pub fn reading_at(self, reading: Clock) -> Self {
        let shift = if self.deviation == Some(Deviation::ClockOffByOneDay) {
            1
        } else {
            0
        };
        let zone = self.clock.map_or(reading.zone, |c| c.zone);
        Self {
            clock: Some(Clock {
                zone,
                ..reading.plus_days(shift)
            }),
            ..self
        }
    }
}

/// The time zone Tableau reads its clock in: a name of the IANA time zone database
/// (`America/Los_Angeles`, `UTC`). A property of the Tableau site (the server's zone on Tableau
/// Server), never of the viewer's browser (`docs/spikes/functions.md`, "The clock"). Held
/// inline so that [`Clock`] and [`PlanOptions`] stay `Copy`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Zone {
    name: [u8; Self::MAX_NAME],
    len: u8,
}

impl Zone {
    /// The longest name held; the longest in the database is 32 bytes.
    pub const MAX_NAME: usize = 48;

    /// Coordinated Universal Time.
    pub const UTC: Self = {
        let mut name = [0; Self::MAX_NAME];
        name[0] = b'U';
        name[1] = b'T';
        name[2] = b'C';
        Self { name, len: 3 }
    };

    /// The zone the database names `name`, under its canonical spelling. `None` for a name the
    /// database does not hold, or a fixed offset (a site's zone has daylight saving time).
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        let tz = jiff::tz::db().get(name.trim()).ok()?;
        let canonical = tz.iana_name()?;
        let bytes = canonical.as_bytes();
        let mut held = [0; Self::MAX_NAME];
        held.get_mut(..bytes.len())?.copy_from_slice(bytes);
        Some(Self {
            name: held,
            len: u8::try_from(bytes.len()).ok()?,
        })
    }

    /// The zone's name.
    #[must_use]
    pub fn name(&self) -> &str {
        self.name
            .get(..usize::from(self.len))
            .and_then(|b| std::str::from_utf8(b).ok())
            .unwrap_or("UTC")
    }

    /// The wall-clock date and time in this zone `seconds` after 1970-01-01T00:00:00Z, as
    /// seconds since 1970-01-01T00:00:00 on that wall clock.
    fn wall(self, seconds: i64) -> Option<i64> {
        let tz = jiff::tz::db().get(self.name()).ok()?;
        let offset = tz.to_offset(jiff::Timestamp::from_second(seconds).ok()?);
        Some(seconds + i64::from(offset.seconds()))
    }
}

impl std::fmt::Debug for Zone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

impl std::fmt::Display for Zone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// A reading of Tableau's clock: a wall-clock date and time of day in a time zone, the one
/// Tableau evaluates `TODAY()` and `NOW()` in (`docs/spikes/functions.md`, "The clock").
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Clock {
    /// Days since 1970-01-01.
    days: i64,
    /// Seconds since midnight, `0..86_400`.
    seconds: u32,
    /// The zone the wall clock is in.
    zone: Zone,
}

impl Clock {
    /// The wall-clock time in `zone` of the instant `text` names, an RFC 3339 date-time
    /// (`2024-01-31T13:45:00Z`, `2024-01-31T13:45:00.250+02:00`); fractions of a second are
    /// dropped. `None` for anything else.
    #[must_use]
    pub fn at(text: &str, zone: Zone) -> Option<Self> {
        let instant = Self::instant(text)?;
        Some(Self {
            zone,
            ..Self::from_unix(zone.wall(instant)?)
        })
    }

    /// [`Clock::at`] in UTC.
    #[must_use]
    pub fn parse_rfc3339(text: &str) -> Option<Self> {
        Self::at(text, Zone::UTC)
    }

    /// The wall-clock time in `zone` `seconds` before the instant `text` names (see
    /// [`Clock::at`]).
    #[must_use]
    pub fn before(text: &str, zone: Zone, seconds: i64) -> Option<Self> {
        let instant = Self::instant(text)?.checked_sub(seconds)?;
        Some(Self {
            zone,
            ..Self::from_unix(zone.wall(instant)?)
        })
    }

    /// The reading `text` names: an RFC 3339 instant and, in brackets after it, the time zone
    /// Tableau reads its clock in (RFC 9557: `2026-12-13T01:28:36Z[America/Los_Angeles]`). `None`
    /// for anything else, an instant without a zone included: a zone is never guessed.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let (instant, zone) = text.trim().strip_suffix(']')?.split_once('[')?;
        Self::at(
            instant,
            Zone::parse(zone.strip_prefix('!').unwrap_or(zone))?,
        )
    }

    /// The zone of the reading.
    #[must_use]
    pub const fn zone(self) -> Zone {
        self.zone
    }

    /// Seconds since 1970-01-01T00:00:00Z of the instant `text` names in RFC 3339.
    fn instant(text: &str) -> Option<i64> {
        let text = text.trim();
        let (date, rest) = text.split_once(['T', 't', ' '])?;
        let (year, month, day) = crate::literal::date(date)?;
        let (time, offset) = if let Some(time) = rest.strip_suffix(['Z', 'z']) {
            (time, 0)
        } else {
            let at = rest.rfind(['+', '-'])?;
            let (time, zone) = rest.split_at(at);
            let sign = if zone.starts_with('-') { -1 } else { 1 };
            let (h, m) = zone.get(1..)?.split_once(':')?;
            let (h, m): (i64, i64) = (h.parse().ok()?, m.parse().ok()?);
            if h > 23 || m > 59 {
                return None;
            }
            (time, sign * (h * 60 + m))
        };
        let time = time.split_once('.').map_or(time, |(whole, _)| whole);
        let (h, m, s) = crate::literal::time(time)?;
        let local = crate::literal::days_from_civil(i64::from(year), month, day) * 86_400
            + i64::from(h * 3600 + m * 60 + s);
        Some(local - offset * 60)
    }

    /// The wall-clock time in UTC `seconds` after 1970-01-01T00:00:00Z.
    #[must_use]
    pub const fn from_unix(seconds: i64) -> Self {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "rem_euclid of 86400 is in 0..86400"
        )]
        Self {
            days: seconds.div_euclid(86_400),
            seconds: seconds.rem_euclid(86_400) as u32,
            zone: Zone::UTC,
        }
    }

    /// The reading a plan writes as `value`: a date at its midnight, or a date-time, on a wall
    /// clock in UTC until [`PlanOptions::reading_at`] gives it the options' zone. `None` for
    /// anything else.
    #[must_use]
    pub fn from_literal(value: &rfm_ir::plan::Literal) -> Option<Self> {
        use rfm_ir::plan::Literal;
        let (date, time) = match value {
            Literal::Date { value } => (value.as_str(), "00:00:00"),
            Literal::DateTime { value } => value.split_once('T')?,
            _ => return None,
        };
        let (year, month, day) = crate::literal::date(date)?;
        let (h, m, s) = crate::literal::time(time)?;
        Some(Self::from_unix(
            crate::literal::days_from_civil(i64::from(year), month, day) * 86_400
                + i64::from(h * 3600 + m * 60 + s),
        ))
    }

    /// The reading at the same time of day on the date of `day`.
    #[must_use]
    pub const fn on(self, day: Self) -> Self {
        Self {
            days: day.days,
            seconds: self.seconds,
            zone: self.zone,
        }
    }

    /// The same reading `days` days later (earlier when negative).
    #[must_use]
    pub const fn plus_days(self, days: i64) -> Self {
        Self {
            days: self.days + days,
            seconds: self.seconds,
            zone: self.zone,
        }
    }

    /// The date, `YYYY-MM-DD`: what `TODAY()` returns.
    #[must_use]
    pub fn date(self) -> String {
        let (y, m, d) = crate::literal::civil_from_days(self.days);
        format!("{y:04}-{m:02}-{d:02}")
    }

    /// The date and time, `YYYY-MM-DDTHH:MM:SS`: what `NOW()` returns.
    #[must_use]
    pub fn date_time(self) -> String {
        let s = self.seconds;
        format!(
            "{}T{:02}:{:02}:{:02}",
            self.date(),
            s / 3600,
            s / 60 % 60,
            s % 60
        )
    }
}

/// Planning rules that can be switched. A rule proven against Tableau, or that refuses by name what
/// it cannot prove, is on by default and can be switched off to plan as an earlier version did: to
/// compare, or to isolate a defect. A rule not yet proven is off unless asked for, and is never set
/// when migrating.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Experiments {
    /// Rule R2 of `docs/spikes/data-model.md`: a worksheet that reads several logical tables of
    /// one relationship tree, every measure reading its root, is planned across model
    /// relationships on integer keys. Off, such a worksheet is blocked (`multipleTables`).
    pub relationships: bool,
    /// Geographic maps (`docs/spikes/maps.md`): a generated latitude, longitude or geometry is
    /// looked up in the staged gazetteer by the finest geographic role of the view, within its
    /// parent role when the view holds it ([`rfm_ir::plan::ColumnDefinition::Geocode`]),
    /// instead of blocking.
    pub maps: bool,
    /// Rule S1 of `docs/spikes/data-model.md`: a measure the view is sorted by and does not
    /// show is a result column where Tableau's summary data lists it (a data source of one
    /// logical table, neither Measure Names nor Measure Values on the view), and is not asked
    /// for where it does not. Off, every such measure the result would not return blocks
    /// (`lostField:sortMeasure`), as before the rule.
    pub sort_measures: bool,
    /// The forms of rule 11 of `planner/filters.rs` (a condition filter) that no capture has
    /// judged: a condition that reads a parameter, and one that reads text. Off, they block as
    /// `conditionFilter:parameter` and `conditionFilter:text`.
    pub conditions: bool,
    /// Keep up to the bound of 16 query texts in a worksheet module that exceeds it.
    /// Fusion still uses the module it would get with this off.
    pub partial_bound: bool,
}

impl Default for Experiments {
    fn default() -> Self {
        Self {
            relationships: true,
            maps: false,
            sort_measures: true,
            conditions: false,
            partial_bound: false,
        }
    }
}

/// A deliberate violation of one planning rule, used only to check that the value gate (G1)
/// has teeth on that rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Deviation {
    /// FIXED values are computed over the whole table, ignoring their dimensions.
    FixedIgnoresDimensions,
    /// INCLUDE values are aggregated at the view's grain instead of the combined grain.
    IncludeAtViewGrain,
    /// EXCLUDE keeps the grouping of the excluded columns.
    ExcludeKeepsGrouping,
    /// EXCLUDE values ignore the dimension filters on the columns they exclude (removing the
    /// grouping removes the filtering too).
    ExcludeIgnoresFilters,
    /// Dimension filters are not applied, and no query-time value (EXCLUDE, a total) reapplies
    /// any filter, the context filters on its removed columns included.
    IgnoreDimensionFilters,
    /// INCLUDE and EXCLUDE values are computed before dimension filters, like FIXED values.
    LodIgnoresDimensionFilters,
    /// Running sums ignore their partitions.
    RunningSumUnpartitioned,
    /// A group exists only when one of its measures is not null.
    ExistenceFromMeasures,
    /// Data source filters are not applied when the model table is written.
    DatasourceFilterIgnored,
    /// Context filters are not applied.
    ContextFilterIgnored,
    /// The bounds of a range or member range are exclusive (text bounds are left as they are).
    RangeBoundsExclusive,
    /// A range keeps null values.
    RangeKeepsNull,
    /// Condition filters are not applied.
    ConditionFilterIgnored,
    /// A condition filter keeps the members for which the condition is null: its ranges keep
    /// null, and a staged condition column kept at true keeps every value but false.
    ConditionKeepsNull,
    /// A `%null%` member is left out of a member filter's list.
    NullMemberIgnored,
    /// Measure filters are not applied.
    MeasureFilterIgnored,
    /// An action filter with nothing selected shows all values where the action says it excludes
    /// all, and the reverse.
    ActionClearingInverted,
    /// Weeks start one day later than the data source says.
    WeekStartShifted,
    /// Every parameter is read at another value of its domain than the state's.
    ParameterOtherValue,
    /// A condition a parameter's value decides takes the other branch.
    ParameterOtherBranch,
    /// A filter on a parameter condition (`docs/spikes/parameters.md`, P5) is not applied.
    ParameterFilterDropped,
    /// Set membership is inverted: In is Out and Out is In.
    SetMembershipInverted,
    /// A worksheet of one logical table keeps only the rows that match a row of every logical
    /// table related to it, as an inner join of the tables would, instead of reading its table
    /// alone.
    RelationshipAsInnerJoin,
    /// A lookup joins the next one-side key to each row's values, wrapping the last key.
    LookupIgnoresKey,
    /// A lookup calculation is not nulled when its one-side row is unmatched.
    LookupOnUnmatched,
    /// An aggregate of a join calculation counts each root row once, without the join weight.
    JoinCalcAsLookup,
    /// A native measure filtered by a join calculation loses its unjoined root rows.
    JoinFilterDropsUnjoined,
    /// The conditions on a parameter inside a measure's aggregate (`docs/spikes/parameters.md`,
    /// P6) are not applied: the aggregate runs over every row its other conditions keep.
    ParameterConditionDropped,
    /// A parameter shown on the view (`docs/spikes/parameters.md`, P8) shows another value of
    /// its domain than the state's; every other use reads the state's value.
    ParameterShownOtherValue,
    /// Table calculations ignore their partitions: every calculation addresses the whole
    /// result.
    TableCalcUnpartitioned,
    /// Table calculations address their rows in the reverse order.
    TableCalcReversed,
    /// A non-nested field sort orders by the measure at each mark, not across partitions.
    /// On the one census worksheet that plans by it, both grains give the same order, so this
    /// does not fail G1 there.
    ComputedSortAtMark,
    /// A manual default sort ranks its listed members in ordinal literal order, not list order.
    DefaultSortIgnored,
    /// Window frames end one row later than they should.
    TableCalcFrameOffByOne,
    /// A window over the whole partition stops at the current mark, as a running window would.
    TableCalcWholeWindowRunning,
    /// Percent of total divides by the total over the partition instead of the addressing.
    PctTotalWrongScope,
    /// Layers that Tableau lists once each share their rows instead.
    MergeLayerCopies,
    /// Marks-card dimensions partition a table calculation that runs along a shelf with no
    /// dimension, or a percent of total on stacking marks along a shelf with dimensions,
    /// instead of being its addressing.
    MarksCardPartitions,
    /// A marks-card dimension whose group the table calculation runs along partitions it,
    /// instead of being addressed with its group.
    GroupBasePartitions,
    /// Panes at different grains are planned as one grain, the view's.
    PanesAtViewGrain,
    /// MIN and MAX of a boolean order true before false (MAX is AND, MIN is OR).
    BooleanOrderReversed,
    /// A FIXED value computed in the query, because a context filter removes rows, does not
    /// reapply the context filters: it is computed over every row the data source filters keep.
    FixedIgnoresContextFilters,
    /// A FIXED value nested in another FIXED expression is aggregated by it over the rows,
    /// instead of once per distinct combination of both expressions' dimensions.
    NestedFixedPerRow,
    /// A nested FIXED value's inner window is computed apart from the same window met
    /// elsewhere in the expression, so an expression comparing the two compares two separate
    /// floating-point sums.
    NestedValueRecomputed,
    /// A boolean carried across grains as its code is read back with 1 as false and 0 as true.
    BooleanGrainCodeSwapped,
    /// A top-N filter ranks under the dimension filters too, as if they were context filters.
    TopNAfterDimensionFilters,
    /// A Viz in Tooltip filter keeps no row, as if the worksheet showed only the marks of a
    /// hover and none were hovered.
    TooltipFilterEmpty,
    /// In a view that shows Measure Names without Measure Values, the measures every layer draws
    /// are filled on the rows of the layer whose name sorts first only, instead of on every
    /// layer's rows.
    NameLayersSharedFirst,
    /// In a view that shows Measure Names without Measure Values, a Measure Names filter keeps
    /// only the layers whose axis measure it lists; in a view that shows neither, it keeps only
    /// the measures of the view it lists.
    MeasureNamesFilterApplied,
    /// An unpivoted query computes every Measure Names member without filtering the result.
    MeasureNamesUnfiltered,
    /// Table-calculation filters (stage 8) are not applied.
    TableCalcFilterIgnored,
    /// A full range's members are taken one higher than the date part's (hour 1 to 24).
    FullRangeShifted,
    /// The clock reads one day earlier than the reading the plan is made under: `TODAY()` and
    /// `NOW()` return the day before.
    ClockOffByOneDay,
    /// A filter action with several fields keeps every combination of the selected marks'
    /// values, one list per field, instead of the selected marks' tuples.
    ActionTuplesIndependent,
    /// A filter action with several fields filters by the first field only, as the filter that
    /// Tableau reports for it lists.
    ActionFieldsFirstOnly,
    /// A filter action whose target is a dashboard filters its source worksheet too.
    ActionSourceFiltered,
    /// A filter action on all fields whose source shows a date part or truncation filters its
    /// targets on the date as it is, instead of on that part.
    ActionDatePartIgnored,
    /// A selection on one source of a filter action whose sources show different fields sets
    /// the target filters of the other sources to a selection of no marks, instead of to their
    /// clearing state.
    ActionOtherSourcesEmpty,
    /// Scenario selections keep competing filters instead of clearing or releasing them.
    FiltersAccumulate,
    /// A filter control's relevant domain is listed under its own filter too.
    DomainOwnFilterApplied,
    /// A filter control's database domain is listed under the worksheet's filters, as a
    /// relevant domain is.
    DatabaseDomainFiltered,
    /// A filter control whose workbook names no domain lists the relevant values instead of
    /// Tableau's default, all values in the database.
    DefaultDomainRelevant,
    /// A context filter control's relevant domain is listed under the worksheet's dimension
    /// filters too, as any other control's is (rule D2c of `planner/controls.rs`).
    ContextDomainSeesDimensionFilters,
    /// A range control's bounds are taken over the marks the measure filters keep.
    RangeDomainMeasureFiltered,
    /// A set on the Filters shelf keeps the rows Out of the set instead of those In it (rule 10
    /// of `planner/filters.rs`).
    SetFilterInverted,
    /// Worksheets of a dashboard are fused into one query whatever their filters: every member
    /// reads the rows of the first member's filters.
    FusionIgnoresFilters,
    /// A member of a fused query over several grains reads every row of the union instead of
    /// the rows of its own grain.
    FusionGrainIgnored,
    /// A group's value is the value of the field it groups (as the group's type): no member is
    /// renamed and nothing goes to "Other".
    GroupIgnored,
    /// A bin's index rounds up (`CEILING(x / size)`) instead of down.
    BinRoundsUp,
    /// The time part of `MAKEDATETIME(d, t)` on a shelf is read from `d` instead of `t`.
    MakeDateTimeClockOfDate,
    /// The time part of `MAKEDATETIME(d, t)` on a shelf is read from `t` one hour later.
    MakeDateTimeHourShifted,
    /// A FIXED value nested in a row expression of another level-of-detail body is read
    /// as its aggregate's argument on each row, not as the aggregate over its dimensions
    /// (rule L10).
    NestedFixedRowValue,
    /// A FIXED value nested in a row expression of another level-of-detail body is computed
    /// within each combination of the outer expression's dimensions as well as its own
    /// (reading R2 of rule L10).
    NestedFixedInOuterPartition,
    /// An expression of EXCLUDE values inside a larger expression under SUM is summed over the
    /// rows of each mark, as a repeated row value would be, instead of taken once per mark
    /// (rule L-X).
    ExcludeSummedPerRow,
    /// In a view whose layers Measure Names names only some of, every layer is named by its
    /// axis measure, as if Measure Names were on every layer's marks card.
    UnnamedLayersNamed,
    /// In a union of grains, a result column is filled on every grain that groups by the column
    /// it reads, also where its field is not shown, when another field shares the column.
    SharedColumnFilled,
    /// Layers that Tableau lists once (side by side, or a dual axis in an arrangement seen to list
    /// once) are listed once per layer instead, each copy a whole row.
    LayersListedPerLayer,
    /// A total is the sum of the view's marks instead of its measures over the coarser grain.
    /// The data run realizes it (the planner and the emitters do not read it): it replaces
    /// each total's rows by the sum of the worksheet's own rows across the total's dimensions.
    TotalSumsMarks,
    /// A measure beside Measure Values that Tableau carries on every member's row gets rows of
    /// its own instead, on which Measure Names and Measure Values are empty, and is empty on the
    /// members' rows.
    CarriedMeasureOwnRows,
    /// `SUM` of a value that reads no field, in a data source of several logical tables, is
    /// summed over the rows of the table the query is planned on instead of taken once per
    /// mark (rule M3).
    ConstantSumOverRows,
    /// A measure the view is sorted by and does not show returns its value negated (rule S1).
    SortMeasureNegated,
    /// A measure the view sorts by and no pane draws, in a view whose panes are at different
    /// grains, is null on every set's rows, instead of listed at each set's own grain where the
    /// set holds no Measure Names.
    SortMeasureUnfilled,
    /// A measure a finer pane draws is filled on a coarser pane's rows, at the coarser grain,
    /// where a dimension of the finer pane reads something the coarser dimensions do not,
    /// instead of left empty there.
    FinerMeasureFilled,
    /// A finer pane's numeric literal axis is also filled on the coarser rows.
    FinerLiteralAxisFilled,
    /// A count that a finer pane draws is empty on the rows of a coarser pane at the view's
    /// empty grain that holds no field on its marks card, instead of the count over all rows.
    EmptyGrainCountUnfilled,
    /// That count is filled over all rows in every view that shows the worksheet, instead of
    /// only where another worksheet on the same dashboard computes it at the empty grain under
    /// the same filters.
    EmptyGrainFillUnshared,
    /// `SUM`, `COUNT` or `AVG` of a row-level value read only through FIXED values is taken
    /// over the rows of the mark instead of once per combination of the FIXED values'
    /// dimensions (rule L9).
    FixedGrainOverRows,
    /// Rule L9's aggregate takes the value once per mark (the column's one value) even where
    /// the view does not group by every dimension of the FIXED values, instead of iterating
    /// the combinations of the ones it does not group by.
    FixedGrainOncePerMark,
    /// In a view whose layers Measure Names names only some of, a named layer's axis measure is
    /// empty on the rows of the unnamed layer that draws an aggregate calculation on its marks
    /// card, as on the rows of a layer that fills only what it draws.
    UnnamedFlagUnfilled,
    /// In a view whose layers Measure Names names only some of, the arrangements whose fill is not
    /// established plan as the rule for their kind would: a named axis measure stays empty on the
    /// rows of an unnamed layer of a dual axis that draws only aggregations of fields, and one that
    /// aggregates a constant is filled beside an unnamed layer's aggregate calculation, as is one
    /// beside a calculation drawn only on the unnamed axis that does not read it; instead of
    /// blocking all three.
    UnnamedFillUndecided,
    /// In a view of layers at one grouping that share their table calculations, every layer's
    /// rows fill every table calculation, instead of only those the layer's panes draw.
    LayerCalcsFilled,
    /// An area chart's series are not padded along its continuous axis: the query lists only
    /// the groups with rows.
    AreaUnpadded,
    /// A factor taken out of `SUM` or `AVG` over a parameter's large domain
    /// (`docs/spikes/parameters.md`, form 3) is left out: the aggregate of `k * x`, `x / k` or
    /// `-x` is the aggregate of `x`.
    FactorDropped,
    /// A table calculation along a dimension inside the headers of a discrete aggregate plans
    /// as if the aggregate were not there: its addressing orders by the dimensions alone.
    DiscreteAggregateIgnored,
    /// An area chart with Stack Marks off is padded along its continuous axis as a stacked one
    /// is, listing a null mark for every series at every value of the axis.
    UnstackedAreaPadded,
    /// A view of lines or areas over discrete headers is not padded along its inner header: the
    /// query lists only the pairings of a header member and a series with rows, and checks
    /// nothing at run time.
    HeaderUnpadded,
    /// A table calculation along a text dimension whose members have aliases orders it by the
    /// stored text, not the alias text Tableau orders by, and checks nothing at run time.
    AliasOrderIgnored,
    /// A total (`TOTAL` or percent of total) reapplies only the dimension filters on the columns
    /// it removes, so the rows a context filter on them removes count in it, and a top-N filter
    /// on them is dropped instead of blocking.
    TotalKeepsDimensionFiltersOnly,
    /// A parameter Tableau opens on a field's value when the workbook opens
    /// (`parameter:fieldDefault`) opens on its saved value instead: the plan has no opening
    /// query, and the run plans under the saved value rather than the one Tableau opened on.
    OpenOnSavedValue,
    /// A relationship's part computed by a calculation (rule R2.11) compares the first field
    /// the calculation reads, uncomputed, with the other end's part: a date calculation relates
    /// on the date-time itself.
    ComputedKeyRawField,
    /// The value that orders a header's members by a field
    /// ([`QueryPlan::order_values`](rfm_ir::plan::QueryPlan)) is the field's aggregate over the
    /// whole view, not over each member's rows: every member has the same value.
    OrderValueUnpartitioned,
    /// In a view of layers one of which draws Measure Values on its axis, that layer's rows hold
    /// only the members: a measure on its marks card or on the marks card for all panes is empty
    /// on them, instead of filled as on the other layers' rows.
    ValuesLayerDrawsOnlyMembers,
    /// A generated latitude reads the gazetteer's longitude of its member, and a generated
    /// longitude its latitude (maps, `docs/spikes/maps.md`).
    GeocodeCoordinatesSwapped,
    /// A view of Measure Values whose filter on Measure Names a state leaves with no measure
    /// ticked keeps the measures the workbook saved ticked: the plan computes them instead of
    /// showing nothing.
    NothingTickedKeepsLast,
    /// A top-N filter ranked by a value that reads a parameter (`docs/spikes/filters.md`,
    /// rule 5) ranks by that value at another value of each parameter than the state's, while
    /// the view shows it at the state's.
    TopNRankedAtOtherValue,
    /// A scenario step that sets a relative-date filter (`docs/spikes/filters.md`, the
    /// relative-date step) leaves the filter as the workbook saved it.
    RelativeDateStepIgnored,
    /// Layers of a map placed at different points (`MAKEPOINT` of different arguments) are taken
    /// as copies of one grain at the view's point, as if what computes their values agreed
    /// (maps, `docs/spikes/maps.md`). Captured basis of the rule it breaks: two layered sheets of
    /// a public workbook list one row per layer of one grouping, each at its own point, every
    /// such layer's `COLLECT` filled on each row (spatial columns are not compared by G1).
    LayerPointsShared,
}

impl Deviation {
    /// Every deviation, in declaration order.
    pub const ALL: &'static [Self] = &[
        Self::FixedIgnoresDimensions,
        Self::IncludeAtViewGrain,
        Self::ExcludeKeepsGrouping,
        Self::ExcludeIgnoresFilters,
        Self::IgnoreDimensionFilters,
        Self::LodIgnoresDimensionFilters,
        Self::RunningSumUnpartitioned,
        Self::ExistenceFromMeasures,
        Self::DatasourceFilterIgnored,
        Self::ContextFilterIgnored,
        Self::RangeBoundsExclusive,
        Self::RangeKeepsNull,
        Self::ConditionFilterIgnored,
        Self::ConditionKeepsNull,
        Self::NullMemberIgnored,
        Self::MeasureFilterIgnored,
        Self::ActionClearingInverted,
        Self::WeekStartShifted,
        Self::ParameterOtherValue,
        Self::ParameterOtherBranch,
        Self::ParameterFilterDropped,
        Self::SetMembershipInverted,
        Self::RelationshipAsInnerJoin,
        Self::LookupIgnoresKey,
        Self::LookupOnUnmatched,
        Self::JoinCalcAsLookup,
        Self::JoinFilterDropsUnjoined,
        Self::ParameterConditionDropped,
        Self::ParameterShownOtherValue,
        Self::TableCalcUnpartitioned,
        Self::TableCalcReversed,
        Self::ComputedSortAtMark,
        Self::DefaultSortIgnored,
        Self::TableCalcFrameOffByOne,
        Self::TableCalcWholeWindowRunning,
        Self::PctTotalWrongScope,
        Self::MergeLayerCopies,
        Self::MarksCardPartitions,
        Self::GroupBasePartitions,
        Self::PanesAtViewGrain,
        Self::BooleanOrderReversed,
        Self::FixedIgnoresContextFilters,
        Self::NestedFixedPerRow,
        Self::NestedValueRecomputed,
        Self::BooleanGrainCodeSwapped,
        Self::TopNAfterDimensionFilters,
        Self::TooltipFilterEmpty,
        Self::NameLayersSharedFirst,
        Self::MeasureNamesFilterApplied,
        Self::MeasureNamesUnfiltered,
        Self::TableCalcFilterIgnored,
        Self::FullRangeShifted,
        Self::ClockOffByOneDay,
        Self::ActionTuplesIndependent,
        Self::ActionFieldsFirstOnly,
        Self::ActionSourceFiltered,
        Self::ActionDatePartIgnored,
        Self::ActionOtherSourcesEmpty,
        Self::FiltersAccumulate,
        Self::DomainOwnFilterApplied,
        Self::DatabaseDomainFiltered,
        Self::DefaultDomainRelevant,
        Self::ContextDomainSeesDimensionFilters,
        Self::RangeDomainMeasureFiltered,
        Self::SetFilterInverted,
        Self::FusionIgnoresFilters,
        Self::FusionGrainIgnored,
        Self::GroupIgnored,
        Self::BinRoundsUp,
        Self::MakeDateTimeClockOfDate,
        Self::MakeDateTimeHourShifted,
        Self::NestedFixedRowValue,
        Self::NestedFixedInOuterPartition,
        Self::ExcludeSummedPerRow,
        Self::UnnamedLayersNamed,
        Self::SharedColumnFilled,
        Self::LayersListedPerLayer,
        Self::TotalSumsMarks,
        Self::CarriedMeasureOwnRows,
        Self::ConstantSumOverRows,
        Self::SortMeasureNegated,
        Self::SortMeasureUnfilled,
        Self::FinerMeasureFilled,
        Self::FinerLiteralAxisFilled,
        Self::EmptyGrainCountUnfilled,
        Self::EmptyGrainFillUnshared,
        Self::FixedGrainOverRows,
        Self::FixedGrainOncePerMark,
        Self::UnnamedFlagUnfilled,
        Self::UnnamedFillUndecided,
        Self::LayerCalcsFilled,
        Self::AreaUnpadded,
        Self::FactorDropped,
        Self::DiscreteAggregateIgnored,
        Self::UnstackedAreaPadded,
        Self::HeaderUnpadded,
        Self::AliasOrderIgnored,
        Self::TotalKeepsDimensionFiltersOnly,
        Self::OpenOnSavedValue,
        Self::ComputedKeyRawField,
        Self::OrderValueUnpartitioned,
        Self::ValuesLayerDrawsOnlyMembers,
        Self::GeocodeCoordinatesSwapped,
        Self::NothingTickedKeepsLast,
        Self::TopNRankedAtOtherValue,
        Self::RelativeDateStepIgnored,
        Self::LayerPointsShared,
    ];

    /// The deviation's stable name, in kebab case.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::FixedIgnoresDimensions => "fixed-ignores-dimensions",
            Self::IncludeAtViewGrain => "include-at-view-grain",
            Self::ExcludeKeepsGrouping => "exclude-keeps-grouping",
            Self::ExcludeIgnoresFilters => "exclude-ignores-filters",
            Self::IgnoreDimensionFilters => "ignore-dimension-filters",
            Self::LodIgnoresDimensionFilters => "lod-ignores-dimension-filters",
            Self::RunningSumUnpartitioned => "running-sum-unpartitioned",
            Self::ExistenceFromMeasures => "existence-from-measures",
            Self::DatasourceFilterIgnored => "datasource-filter-ignored",
            Self::ContextFilterIgnored => "context-filter-ignored",
            Self::RangeBoundsExclusive => "range-bounds-exclusive",
            Self::RangeKeepsNull => "range-keeps-null",
            Self::ConditionFilterIgnored => "condition-filter-ignored",
            Self::ConditionKeepsNull => "condition-keeps-null",
            Self::NullMemberIgnored => "null-member-ignored",
            Self::MeasureFilterIgnored => "measure-filter-ignored",
            Self::ActionClearingInverted => "action-clearing-inverted",
            Self::WeekStartShifted => "week-start-shifted",
            Self::ParameterOtherValue => "parameter-other-value",
            Self::ParameterOtherBranch => "parameter-other-branch",
            Self::ParameterFilterDropped => "parameter-filter-dropped",
            Self::SetMembershipInverted => "set-membership-inverted",
            Self::RelationshipAsInnerJoin => "relationship-as-inner-join",
            Self::LookupIgnoresKey => "lookup-ignores-key",
            Self::LookupOnUnmatched => "lookup-on-unmatched",
            Self::JoinCalcAsLookup => "join-calc-as-lookup",
            Self::JoinFilterDropsUnjoined => "join-filter-drops-unjoined",
            Self::ParameterConditionDropped => "parameter-condition-dropped",
            Self::ParameterShownOtherValue => "parameter-shown-other-value",
            Self::TableCalcUnpartitioned => "table-calc-unpartitioned",
            Self::TableCalcReversed => "table-calc-reversed",
            Self::ComputedSortAtMark => "computed-sort-at-mark",
            Self::DefaultSortIgnored => "default-sort-ignored",
            Self::TableCalcFrameOffByOne => "table-calc-frame-off-by-one",
            Self::TableCalcWholeWindowRunning => "table-calc-whole-window-running",
            Self::PctTotalWrongScope => "pct-total-wrong-scope",
            Self::MergeLayerCopies => "merge-layer-copies",
            Self::MarksCardPartitions => "marks-card-partitions",
            Self::GroupBasePartitions => "group-base-partitions",
            Self::PanesAtViewGrain => "panes-at-view-grain",
            Self::BooleanOrderReversed => "boolean-order-reversed",
            Self::FixedIgnoresContextFilters => "fixed-ignores-context-filters",
            Self::NestedFixedPerRow => "nested-fixed-per-row",
            Self::NestedValueRecomputed => "nested-value-recomputed",
            Self::BooleanGrainCodeSwapped => "boolean-grain-code-swapped",
            Self::TopNAfterDimensionFilters => "top-n-after-dimension-filters",
            Self::TooltipFilterEmpty => "tooltip-filter-empty",
            Self::NameLayersSharedFirst => "name-layers-shared-first",
            Self::MeasureNamesFilterApplied => "measure-names-filter-applied",
            Self::MeasureNamesUnfiltered => "measure-names-unfiltered",
            Self::TableCalcFilterIgnored => "table-calc-filter-ignored",
            Self::FullRangeShifted => "full-range-shifted",
            Self::ClockOffByOneDay => "clock-off-by-one-day",
            Self::ActionTuplesIndependent => "action-tuples-independent",
            Self::ActionFieldsFirstOnly => "action-fields-first-only",
            Self::ActionSourceFiltered => "action-source-filtered",
            Self::ActionDatePartIgnored => "action-date-part-ignored",
            Self::ActionOtherSourcesEmpty => "action-other-sources-empty",
            Self::FiltersAccumulate => "filters-accumulate",
            Self::DomainOwnFilterApplied => "domain-own-filter-applied",
            Self::DatabaseDomainFiltered => "database-domain-filtered",
            Self::DefaultDomainRelevant => "default-domain-relevant",
            Self::ContextDomainSeesDimensionFilters => "context-domain-sees-dimension-filters",
            Self::RangeDomainMeasureFiltered => "range-domain-measure-filtered",
            Self::SetFilterInverted => "set-filter-inverted",
            Self::FusionIgnoresFilters => "fusion-ignores-filters",
            Self::FusionGrainIgnored => "fusion-grain-ignored",
            Self::GroupIgnored => "group-ignored",
            Self::BinRoundsUp => "bin-rounds-up",
            Self::MakeDateTimeClockOfDate => "makedatetime-clock-of-date",
            Self::MakeDateTimeHourShifted => "makedatetime-hour-shifted",
            Self::NestedFixedRowValue => "nested-fixed-row-value",
            Self::NestedFixedInOuterPartition => "nested-fixed-in-outer-partition",
            Self::ExcludeSummedPerRow => "exclude-summed-per-row",
            Self::UnnamedLayersNamed => "unnamed-layers-named",
            Self::SharedColumnFilled => "shared-column-filled",
            Self::LayersListedPerLayer => "layers-listed-per-layer",
            Self::TotalSumsMarks => "total-sums-marks",
            Self::CarriedMeasureOwnRows => "carried-measure-own-rows",
            Self::ConstantSumOverRows => "constant-sum-over-rows",
            Self::SortMeasureNegated => "sort-measure-negated",
            Self::SortMeasureUnfilled => "sort-measure-unfilled",
            Self::FinerMeasureFilled => "finer-measure-filled",
            Self::FinerLiteralAxisFilled => "finer-literal-axis-filled",
            Self::EmptyGrainCountUnfilled => "empty-grain-count-unfilled",
            Self::EmptyGrainFillUnshared => "empty-grain-fill-unshared",
            Self::FixedGrainOverRows => "fixed-grain-over-rows",
            Self::FixedGrainOncePerMark => "fixed-grain-once-per-mark",
            Self::UnnamedFlagUnfilled => "unnamed-flag-unfilled",
            Self::UnnamedFillUndecided => "unnamed-fill-undecided",
            Self::LayerCalcsFilled => "layer-calcs-filled",
            Self::AreaUnpadded => "area-unpadded",
            Self::FactorDropped => "factor-dropped",
            Self::DiscreteAggregateIgnored => "discrete-aggregate-ignored",
            Self::UnstackedAreaPadded => "unstacked-area-padded",
            Self::HeaderUnpadded => "header-unpadded",
            Self::AliasOrderIgnored => "alias-order-ignored",
            Self::TotalKeepsDimensionFiltersOnly => "total-keeps-dimension-filters-only",
            Self::OpenOnSavedValue => "open-on-saved-value",
            Self::ComputedKeyRawField => "computed-key-raw-field",
            Self::OrderValueUnpartitioned => "order-value-unpartitioned",
            Self::ValuesLayerDrawsOnlyMembers => "values-layer-draws-only-members",
            Self::GeocodeCoordinatesSwapped => "geocode-coordinates-swapped",
            Self::NothingTickedKeepsLast => "nothing-ticked-keeps-last",
            Self::TopNRankedAtOtherValue => "top-n-ranked-at-other-value",
            Self::RelativeDateStepIgnored => "relative-date-step-ignored",
            Self::LayerPointsShared => "layer-points-shared",
        }
    }

    /// The deviation with the given [`Deviation::name`].
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|d| d.name() == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deviations_round_trip() {
        for d in Deviation::ALL {
            assert_eq!(Deviation::from_name(d.name()), Some(*d));
        }
    }

    #[test]
    fn a_clock_reads_an_instant_as_wall_clock_time_in_utc() {
        let c = Clock::parse_rfc3339("2026-12-11T08:28:40Z").unwrap();
        assert_eq!(c.date_time(), "2026-12-11T08:28:40");
        assert_eq!(c.date(), "2026-12-11");
        // An offset moves the reading to UTC, across a day and a year when it must.
        let c = Clock::parse_rfc3339("2025-01-01T01:30:00.999+02:00").unwrap();
        assert_eq!(c.date_time(), "2024-12-31T23:30:00");
        let c = Clock::parse_rfc3339("2024-02-28T23:00:00-01:00").unwrap();
        assert_eq!(c.date_time(), "2024-02-29T00:00:00");
        assert_eq!(c.plus_days(-1).date(), "2024-02-28");
        assert_eq!(c.plus_days(1).date(), "2024-03-01");
        assert_eq!(Clock::from_unix(0).date_time(), "1970-01-01T00:00:00");
        assert_eq!(Clock::from_unix(-1).date_time(), "1969-12-31T23:59:59");
        for bad in [
            "2024-02-30T00:00:00Z",
            "2024-01-01",
            "2024-01-01T25:00:00Z",
            "x",
        ] {
            assert_eq!(Clock::parse_rfc3339(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_clock_reads_a_window_before_an_instant() {
        let instant = "2026-12-13T01:28:36Z";
        assert_eq!(
            Clock::before(instant, Zone::UTC, 86_400)
                .unwrap()
                .date_time(),
            "2026-12-12T01:28:36"
        );
        assert_eq!(
            Clock::before(instant, Zone::UTC, 6 * 3600)
                .unwrap()
                .date_time(),
            "2026-12-12T19:28:36"
        );
        // A whole day before an instant the day daylight saving time ended is 23 hours earlier
        // on the zone's wall clock (12:00 PST, then 13:00 PDT the day before).
        let la = Zone::parse("America/Los_Angeles").unwrap();
        assert_eq!(
            Clock::before("2026-11-01T20:00:00Z", la, 86_400)
                .unwrap()
                .date_time(),
            "2026-10-31T13:00:00"
        );
        assert_eq!(Clock::before("not an instant", Zone::UTC, 0), None);
    }

    #[test]
    fn a_clock_reads_an_instant_on_the_wall_clock_of_its_zone() {
        let la = Zone::parse("America/Los_Angeles").unwrap();
        assert_eq!(la.name(), "America/Los_Angeles");
        // The instant of the triage capture: 12 December in Los Angeles, 13 December in UTC.
        let instant = "2026-12-13T01:28:36Z";
        assert_eq!(
            Clock::at(instant, la).unwrap().date_time(),
            "2026-12-12T17:28:36"
        );
        assert_eq!(Clock::at(instant, Zone::UTC).unwrap().date(), "2026-12-13");
        assert_eq!(Clock::at(instant, la).unwrap().zone(), la);
        // Daylight saving time: seven hours behind UTC in July.
        assert_eq!(
            Clock::at("2026-07-01T06:00:00Z", la).unwrap().date_time(),
            "2026-06-30T23:00:00"
        );
        assert_eq!(
            Clock::at("2026-07-01T06:00:00Z", Zone::parse("Asia/Kolkata").unwrap())
                .unwrap()
                .date_time(),
            "2026-07-01T11:30:00"
        );
        assert_eq!(Zone::parse("utc"), Some(Zone::UTC));
        for bad in ["Pacific", "", "+08:00", "America/Nowhere"] {
            assert_eq!(Zone::parse(bad), None, "{bad}");
        }
        // An instant and a zone in one text; an instant alone is not a reading.
        assert_eq!(
            Clock::parse("2026-12-13T01:28:36Z[America/Los_Angeles]"),
            Clock::at(instant, la)
        );
        for bad in [
            instant,
            "2026-12-13T01:28:36Z[]",
            "2026-12-13T01:28:36Z[Mars/Base]",
        ] {
            assert_eq!(Clock::parse(bad), None, "{bad}");
        }
        // A state's reading takes the zone of the options' clock.
        let options = PlanOptions {
            clock: Clock::at(instant, la),
            ..PlanOptions::default()
        };
        let read = options.reading_at(Clock::from_unix(0)).clock.unwrap();
        assert_eq!(
            (read.date_time().as_str(), read.zone()),
            ("1970-01-01T00:00:00", la)
        );
    }
}
