//! Closed vocabularies of attribute values, each with an `Unknown` escape hatch.

/// Declares an enum over the values of an XML attribute.
///
/// Every enum gets an `Unknown(String)` variant that keeps unrecognized values verbatim, plus
/// `from_xml`, `as_xml` and `is_unknown`.
macro_rules! xml_enum {
    (
        $(#[$meta:meta])*
        pub enum $name:ident {
            $( $(#[$vmeta:meta])* $variant:ident = $xml:literal, )+
        }
    ) => {
        $(#[$meta])*
        #[derive(
            Debug,
            Clone,
            PartialEq,
            Eq,
            PartialOrd,
            Ord,
            Hash,
            serde::Serialize,
            serde::Deserialize,
            schemars::JsonSchema,
        )]
        #[serde(rename_all = "camelCase")]
        pub enum $name {
            $( $(#[$vmeta])* $variant, )+
            /// A value outside the known vocabulary, kept verbatim.
            Unknown(String),
        }

        impl $name {
            /// Maps an XML attribute value to a variant; unrecognized values become `Unknown`.
            #[must_use]
            pub fn from_xml(value: &str) -> Self {
                match value {
                    $( $xml => Self::$variant, )+
                    other => Self::Unknown(other.to_owned()),
                }
            }

            /// The value as written in the XML.
            #[must_use]
            pub fn as_xml(&self) -> &str {
                match self {
                    $( Self::$variant => $xml, )+
                    Self::Unknown(value) => value,
                }
            }

            /// Whether the value is outside the known vocabulary.
            #[must_use]
            pub const fn is_unknown(&self) -> bool {
                matches!(self, Self::Unknown(_))
            }
        }
    };
}

xml_enum! {
    /// Data type of a field (`datatype`).
    pub enum DataType {
        /// `string`
        String = "string",
        /// `integer`
        Integer = "integer",
        /// `real`
        Real = "real",
        /// `date`
        Date = "date",
        /// `datetime`
        DateTime = "datetime",
        /// `boolean`
        Boolean = "boolean",
        /// `spatial`
        Spatial = "spatial",
        /// `table`: the count-of-rows pseudo field of a logical table.
        Table = "table",
    }
}

xml_enum! {
    /// Role of a field (`role`).
    pub enum Role {
        /// `dimension`
        Dimension = "dimension",
        /// `measure`
        Measure = "measure",
    }
}

xml_enum! {
    /// Measurement type of a field or column instance (`type`).
    pub enum FieldType {
        /// `quantitative` (continuous)
        Quantitative = "quantitative",
        /// `nominal` (discrete, unordered)
        Nominal = "nominal",
        /// `ordinal` (discrete, ordered)
        Ordinal = "ordinal",
    }
}

xml_enum! {
    /// Default aggregation of a column (`aggregation`).
    pub enum Aggregation {
        /// `Sum`
        Sum = "Sum",
        /// `Avg`
        Avg = "Avg",
        /// `Min`
        Min = "Min",
        /// `Max`
        Max = "Max",
        /// `Count`
        Count = "Count",
        /// `CountD`
        CountD = "CountD",
        /// `Median`
        Median = "Median",
        /// `Attribute` (ATTR)
        Attribute = "Attribute",
        /// `None`: not aggregated.
        None = "None",
        /// `Year`: date fields default to a year level.
        Year = "Year",
    }
}

xml_enum! {
    /// How a column instance derives from its column (`derivation`): an aggregation, a date
    /// part or truncation, or none.
    pub enum Derivation {
        /// `None`: the column as is (a dimension, or a disaggregated measure).
        None = "None",
        /// `User`: a calculation that aggregates by itself.
        User = "User",
        /// `Sum`
        Sum = "Sum",
        /// `Avg`
        Avg = "Avg",
        /// `Min`
        Min = "Min",
        /// `Max`
        Max = "Max",
        /// `Count`
        Count = "Count",
        /// `CountD`
        CountD = "CountD",
        /// `Median`
        Median = "Median",
        /// `Attribute` (ATTR)
        Attribute = "Attribute",
        /// `Collect` (spatial collect)
        Collect = "Collect",
        /// `InOut` (set membership)
        InOut = "InOut",
        /// `Stdev`
        Stdev = "Stdev",
        /// `StdevP`
        StdevP = "StdevP",
        /// `Var`
        Var = "Var",
        /// `VarP`
        VarP = "VarP",
        /// `Year` (date part)
        Year = "Year",
        /// `Quarter` (date part)
        Quarter = "Quarter",
        /// `Month` (date part)
        Month = "Month",
        /// `Week` (date part)
        Week = "Week",
        /// `Weekday` (date part)
        Weekday = "Weekday",
        /// `Day` (date part)
        Day = "Day",
        /// `Hour` (date part)
        Hour = "Hour",
        /// `Minute` (date part)
        Minute = "Minute",
        /// `Second` (date part)
        Second = "Second",
        /// `MY` (month and year)
        My = "MY",
        /// `MDY` (month, day, year)
        Mdy = "MDY",
        /// `Year-Trunc` (date truncation)
        YearTrunc = "Year-Trunc",
        /// `Quarter-Trunc` (date truncation)
        QuarterTrunc = "Quarter-Trunc",
        /// `Month-Trunc` (date truncation)
        MonthTrunc = "Month-Trunc",
        /// `Week-Trunc` (date truncation)
        WeekTrunc = "Week-Trunc",
        /// `Day-Trunc` (date truncation)
        DayTrunc = "Day-Trunc",
        /// `Hour-Trunc` (date truncation)
        HourTrunc = "Hour-Trunc",
        /// `Minute-Trunc` (date truncation)
        MinuteTrunc = "Minute-Trunc",
        /// `Second-Trunc` (date truncation)
        SecondTrunc = "Second-Trunc",
    }
}

xml_enum! {
    /// Pivot of a column instance (`pivot`).
    pub enum Pivot {
        /// `key`
        Key = "key",
        /// `value`
        Value = "value",
    }
}

xml_enum! {
    /// Class of a calculation (`calculation@class`).
    pub enum CalculationClass {
        /// `tableau`: a formula in the Tableau calculation language.
        Tableau = "tableau",
        /// `bin`: a numeric bin over a column.
        Bin = "bin",
        /// `categorical-bin`: a group of dimension members.
        CategoricalBin = "categorical-bin",
    }
}

xml_enum! {
    /// Domain of a parameter (`param-domain-type`).
    pub enum ParamDomainType {
        /// `any`: any value of the data type.
        All = "any",
        /// `list`: a list of members.
        List = "list",
        /// `range`: a numeric or date range.
        Range = "range",
    }
}

xml_enum! {
    /// Kind of a quick table calculation (`table-calc@type`).
    pub enum TableCalcType {
        /// `PctTotal`: percent of total.
        PctTotal = "PctTotal",
        /// `CumTotal`: running total.
        CumTotal = "CumTotal",
        /// `Difference`
        Difference = "Difference",
        /// `PctDiff`: percent difference.
        PctDiff = "PctDiff",
        /// `PctValue`: percent of.
        PctValue = "PctValue",
        /// `Rank`
        Rank = "Rank",
        /// `Pctile`: percentile.
        Pctile = "Pctile",
        /// `WindowTotal`: moving calculation.
        WindowTotal = "WindowTotal",
    }
}

xml_enum! {
    /// Addressing of a table calculation (`ordering-type`): the direction it computes along.
    pub enum OrderingType {
        /// `Rows`: table across.
        Rows = "Rows",
        /// `Columns`: table down.
        Columns = "Columns",
        /// `Table`
        Table = "Table",
        /// `Pane`
        Pane = "Pane",
        /// `CellInPane`
        CellInPane = "CellInPane",
        /// `Field`: specific fields, listed in the `order` children.
        Field = "Field",
    }
}

xml_enum! {
    /// Class of a filter (`filter@class`).
    pub enum FilterClass {
        /// `categorical`
        Categorical = "categorical",
        /// `quantitative`
        Quantitative = "quantitative",
        /// `relative-date`
        RelativeDate = "relative-date",
    }
}

xml_enum! {
    /// Function of a group filter node (`groupfilter@function`).
    pub enum GroupFilterFunction {
        /// `member`: a single member.
        Member = "member",
        /// `level-members`: all members of a level.
        LevelMembers = "level-members",
        /// `empty-level`: no members of a level.
        EmptyLevel = "empty-level",
        /// `union`
        Union = "union",
        /// `intersection`
        Intersection = "intersection",
        /// `except`: the first child minus the others.
        Except = "except",
        /// `crossjoin`
        Crossjoin = "crossjoin",
        /// `range`: members between `from` and `to`.
        Range = "range",
        /// `end`: top or bottom N.
        End = "end",
        /// `order`: members ordered by an expression.
        Order = "order",
        /// `filter`: members satisfying a condition.
        Filter = "filter",
    }
}

xml_enum! {
    /// Mark type of a pane (`mark@class`).
    pub enum MarkClass {
        /// `Automatic`
        Automatic = "Automatic",
        /// `Bar`
        Bar = "Bar",
        /// `Line`
        Line = "Line",
        /// `Area`
        Area = "Area",
        /// `Square`
        Square = "Square",
        /// `Circle`
        Circle = "Circle",
        /// `Shape`
        Shape = "Shape",
        /// `Text`
        Text = "Text",
        /// `Multipolygon`: a filled map.
        Multipolygon = "Multipolygon",
        /// `Pie`
        Pie = "Pie",
        /// `GanttBar`
        GanttBar = "GanttBar",
        /// `Polygon`
        Polygon = "Polygon",
        /// `Density`
        Density = "Density",
    }
}

xml_enum! {
    /// Encoding channel of a pane (`encodings/<channel>`).
    pub enum EncodingChannel {
        /// `color`
        Color = "color",
        /// `size`
        Size = "size",
        /// `shape`
        Shape = "shape",
        /// `text` (label)
        Text = "text",
        /// `tooltip`
        Tooltip = "tooltip",
        /// `lod` (detail)
        Lod = "lod",
        /// `path`
        Path = "path",
        /// `wedge-size` (pie angle)
        Angle = "wedge-size",
        /// `geometry`
        Geometry = "geometry",
    }
}

xml_enum! {
    /// Kind of a dashboard zone (`type-v2`, or `type` in older documents).
    pub enum ZoneType {
        /// A worksheet: written without a type, with the sheet in `name`.
        Worksheet = "worksheet",
        /// `layout-basic`: the root tiled container.
        LayoutBasic = "layout-basic",
        /// `layout-flow`: a horizontal or vertical container.
        LayoutFlow = "layout-flow",
        /// `text`
        Text = "text",
        /// `title`
        Title = "title",
        /// `bitmap`: an image.
        Bitmap = "bitmap",
        /// `empty`: a blank spacer.
        Empty = "empty",
        /// `web`: a web page.
        Web = "web",
        /// `filter`: a filter control.
        Filter = "filter",
        /// `paramctrl`: a parameter control.
        ParamCtrl = "paramctrl",
        /// `color`: a color legend.
        Color = "color",
        /// `size`: a size legend.
        Size = "size",
        /// `shape`: a shape legend.
        Shape = "shape",
        /// `map`: a map legend.
        Map = "map",
        /// `highlighter`: a highlight control.
        Highlighter = "highlighter",
        /// `dashboard-object`: a button (navigation, download, show/hide).
        DashboardObject = "dashboard-object",
        /// `extension`: a dashboard extension.
        Extension = "extension",
        /// `flipboard`: the story points of a story.
        Flipboard = "flipboard",
        /// `flipboard-nav`: the navigator of a story.
        FlipboardNav = "flipboard-nav",
    }
}

xml_enum! {
    /// Direction of a flow layout container (`param` of a `layout-flow` zone).
    pub enum LayoutDirection {
        /// `horz`
        Horizontal = "horz",
        /// `vert`
        Vertical = "vert",
    }
}

xml_enum! {
    /// Sizing mode of a dashboard or device layout (`size@sizing-mode`).
    pub enum SizingMode {
        /// `fixed`
        Fixed = "fixed",
        /// `automatic`
        Automatic = "automatic",
        /// `range`
        Range = "range",
        /// `vscroll`: fit width, scroll vertically (device layouts).
        VerticalScroll = "vscroll",
        /// `hscroll`: fit height, scroll horizontally.
        HorizontalScroll = "hscroll",
    }
}

xml_enum! {
    /// What triggers an action (`activation@type`). Tableau writes a tooltip-menu action with
    /// no type, or with no `<activation>` element: absent, not [`Activation::Menu`].
    pub enum Activation {
        /// `on-select`
        Select = "on-select",
        /// `on-hover`
        Hover = "on-hover",
        /// `on-menu`
        Menu = "on-menu",
    }
}

xml_enum! {
    /// Command of an `<action>` (`command@command`).
    pub enum ActionCommand {
        /// `tsc:tsl-filter`: a filter action.
        Filter = "tsc:tsl-filter",
        /// `tsc:brush`: a highlight action.
        Highlight = "tsc:brush",
        /// `tsc:goto-sheet`: a navigation action.
        GotoSheet = "tsc:goto-sheet",
    }
}

xml_enum! {
    /// Sort direction (`direction`).
    pub enum SortDirection {
        /// `ASC`
        Ascending = "ASC",
        /// `DESC`
        Descending = "DESC",
    }
}

xml_enum! {
    /// Type of a relation (`relation@type`).
    pub enum RelationType {
        /// `table`
        Table = "table",
        /// `join`
        Join = "join",
        /// `union`
        Union = "union",
        /// `text`: custom SQL.
        Text = "text",
        /// `collection`: the tables of a logical layer.
        Collection = "collection",
        /// `stored-proc`
        StoredProc = "stored-proc",
        /// `pivot`
        Pivot = "pivot",
    }
}

xml_enum! {
    /// Join type (`relation@join`).
    pub enum JoinType {
        /// `inner`
        Inner = "inner",
        /// `left`
        Left = "left",
        /// `right`
        Right = "right",
        /// `full`
        Full = "full",
    }
}

xml_enum! {
    /// Connector class of a connection (`connection@class`).
    pub enum ConnectionClass {
        /// `federated`: the wrapper that holds named connections.
        Federated = "federated",
        /// `hyper`: a Hyper extract.
        Hyper = "hyper",
        /// `dataengine`: an extract, as older versions of Tableau wrote its class: a legacy
        /// `.tde` file or a `.hyper` file.
        DataEngine = "dataengine",
        /// `excel-direct`
        ExcelDirect = "excel-direct",
        /// `textscan`: a text file.
        TextScan = "textscan",
        /// `sqlserver`
        SqlServer = "sqlserver",
        /// `postgres`
        Postgres = "postgres",
        /// `mysql`
        MySql = "mysql",
        /// `oracle`
        Oracle = "oracle",
        /// `snowflake`
        Snowflake = "snowflake",
        /// `bigquery`
        BigQuery = "bigquery",
        /// `databricks`
        Databricks = "databricks",
        /// `sqlproxy`: a published data source.
        SqlProxy = "sqlproxy",
        /// `google-sheets`
        GoogleSheets = "google-sheets",
    }
}

xml_enum! {
    /// Computation of a reference line (`reference-line@formula`).
    pub enum ReferenceLineFormula {
        /// `constant`
        Constant = "constant",
        /// `average`
        Average = "average",
        /// `median`
        Median = "median",
        /// `min`
        Min = "min",
        /// `max`
        Max = "max",
        /// `sum`
        Sum = "sum",
        /// `total`
        Total = "total",
    }
}

xml_enum! {
    /// Scope of a reference line (`reference-line@scope`).
    pub enum ReferenceLineScope {
        /// `per-table`
        PerTable = "per-table",
        /// `per-pane`
        PerPane = "per-pane",
        /// `per-cell`
        PerCell = "per-cell",
    }
}

xml_enum! {
    /// What a window shows (`window@class`).
    pub enum WindowClass {
        /// `worksheet`
        Worksheet = "worksheet",
        /// `dashboard`
        Dashboard = "dashboard",
        /// `storyboard` (a story)
        Storyboard = "storyboard",
    }
}

xml_enum! {
    /// How a window fits a sheet to the room it has (`viewpoint/zoom@type`): a dashboard window,
    /// each sheet to its zone; a worksheet's own tab, the view to the window. Absent: standard,
    /// the sheet's own size, scrolling within its zone.
    pub enum ViewZoom {
        /// `entire-view`: the whole view squeezed into the zone.
        EntireView = "entire-view",
        /// `fit-width`: the zone's width; taller views scroll.
        FitWidth = "fit-width",
        /// `fit-height`: the zone's height; wider views scroll.
        FitHeight = "fit-height",
    }
}

xml_enum! {
    /// What a card around a worksheet view is (`card@type`).
    pub enum CardType {
        /// `pages`: the Pages shelf.
        Pages = "pages",
        /// `marks`: the Marks card.
        Marks = "marks",
        /// `filters`: the Filters shelf.
        Filters = "filters",
        /// `columns`: the Columns shelf.
        Columns = "columns",
        /// `rows`: the Rows shelf.
        Rows = "rows",
        /// `measures`: the Measure Values shelf.
        Measures = "measures",
        /// `title`: the view title.
        Title = "title",
        /// `caption`: the view caption.
        Caption = "caption",
        /// `summary`: the summary card.
        Summary = "summary",
        /// `color`: a color legend.
        Color = "color",
        /// `size`: a size legend.
        Size = "size",
        /// `shape`: a shape legend.
        Shape = "shape",
        /// `map`: a map legend.
        Map = "map",
        /// `filter`: a filter control.
        Filter = "filter",
        /// `parameter`: a parameter control.
        Parameter = "parameter",
        /// `setMembership`: a set control.
        SetMembership = "setMembership",
        /// `highlighter`: a highlighter control.
        Highlighter = "highlighter",
        /// `currpage`: the current page of the Pages shelf (the page player).
        CurrentPage = "currpage",
    }
}
