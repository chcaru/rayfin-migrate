#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
//! Binding of data sources to staged tables, for the ways a data source can read a packaged
//! Hyper file, and the cause a worksheet names when its data source stages nothing
//! (`unstagedSource:<cause>`). Synthetic workbooks only.

use std::io::Cursor;

use rfm_plan::{NameMap, PlanOptions, StagedColumn, StagedTable, plan};
use rfm_tableau::{Limits, extract, read};

const RECORDS: &str = "
        <metadata-records>
          <metadata-record class='column'>
            <remote-name>Amount</remote-name>
            <local-name>[Amount]</local-name>
            <parent-name>[Extract]</parent-name>
            <local-type>real</local-type>
          </metadata-record>
        </metadata-records>";

fn workbook(connection: &str) -> rfm_ir::workbook::Workbook {
    let xml = format!(
        "<?xml version='1.0' encoding='utf-8' ?>
<workbook version='18.1' xmlns:user='http://www.tableausoftware.com/xml/user'>
  <datasources>
    <datasource caption='Book' inline='true' name='federated.book' version='18.1'>
      {connection}
      <column datatype='real' name='[Amount]' role='measure' type='quantitative' />
    </datasource>
  </datasources>
</workbook>
"
    );
    let raw = read(Cursor::new(xml.as_bytes()), "Book.twb", &Limits::default()).unwrap();
    extract(&raw).unwrap().workbook
}

fn staged() -> Vec<StagedTable> {
    vec![StagedTable {
        asset: "Data/book.hyper".to_owned(),
        schema: "Extract".to_owned(),
        table: "Extract".to_owned(),
        delta_table: "book_extract".to_owned(),
        columns: vec![StagedColumn {
            name: "Amount".to_owned(),
            delta_name: "amount".to_owned(),
            delta_type: "double".to_owned(),
            nullable: true,
            distinct_count: Some(7),
            case_folded_distinct_count: None,
            null_count: None,
            trailing_space_count: None,
            non_ascii_count: None,
            off_grid_count: None,
            off_scale_counts: None,
        }],
        row_count: Some(10),
    }]
}

fn bound_delta_name(workbook: &rfm_ir::workbook::Workbook) -> Option<String> {
    let names = NameMap::from_staged(workbook, &staged());
    let binding = names.sources.get("federated.book")?;
    binding.fields.get("[Amount]").map(|c| c.delta_name.clone())
}

#[test]
fn a_federated_connection_to_one_packaged_hyper_file_is_bound() {
    let wb = workbook(&format!(
        "<connection class='federated'>
        <named-connections>
          <named-connection caption='Book' name='hyper.one'>
            <connection class='hyper' dbname='Data/book.hyper' schema='Extract' tablename='Extract' />
          </named-connection>
        </named-connections>
        <relation connection='hyper.one' name='Extract' table='[Extract].[Extract]' type='table' />
        {RECORDS}
      </connection>"
    ));
    assert_eq!(bound_delta_name(&wb).as_deref(), Some("amount"));
}

#[test]
fn an_extract_is_bound() {
    let wb = workbook(&format!(
        "<connection class='federated'>
        <relation connection='db.one' name='Orders' table='[dbo].[Orders]' type='table' />
      </connection>
      <extract count='-1' enabled='true' units='records'>
        <connection class='hyper' dbname='Data/book.hyper' schema='Extract' tablename='Extract'>
          <relation name='Extract' table='[Extract].[Extract]' type='table' />
          {RECORDS}
        </connection>
      </extract>"
    ));
    assert_eq!(bound_delta_name(&wb).as_deref(), Some("amount"));
}

#[test]
fn an_extract_whose_file_name_begins_like_a_bound_asset_is_matched_as_an_extract() {
    // Only a source binding makes a data source bound; an extract whose `dbname` begins with
    // `bound:` is still found by its path's suffix, as any other extract.
    let wb = workbook(&format!(
        "<connection class='federated'>
        <relation connection='db.one' name='Orders' table='[dbo].[Orders]' type='table' />
      </connection>
      <extract count='-1' enabled='true' units='records'>
        <connection class='hyper' dbname='bound:book.hyper' schema='Extract' tablename='Extract'>
          <relation name='Extract' table='[Extract].[Extract]' type='table' />
          {RECORDS}
        </connection>
      </extract>"
    ));
    let mut tables = staged();
    tables[0].asset = "Data/bound:book.hyper".to_owned();
    let names = NameMap::from_staged(&wb, &tables);
    let binding = &names.sources["federated.book"];
    assert_eq!(binding.problems, Vec::<String>::new());
    assert_eq!(binding.fields["[Amount]"].delta_name, "amount");
}

#[test]
fn an_extract_whose_class_is_dataengine_on_a_hyper_file_is_bound() {
    // Older workbooks name the extract engine `dataengine` even when the packaged file is a
    // Hyper file; the file decides what is staged.
    let wb = workbook(&format!(
        "<connection class='federated'>
        <relation connection='db.one' name='Orders' table='[dbo].[Orders]' type='table' />
      </connection>
      <extract count='-1' enabled='true' units='records'>
        <connection class='dataengine' dbname='Data/book.hyper' schema='Extract' tablename='Extract'>
          <relation name='Extract' table='[Extract].[Extract]' type='table' />
          {RECORDS}
        </connection>
      </extract>"
    ));
    assert_eq!(bound_delta_name(&wb).as_deref(), Some("amount"));
}

#[test]
fn an_extract_in_the_older_tde_format_is_not_bound() {
    let wb = workbook(&format!(
        "<connection class='federated'>
        <relation connection='db.one' name='Orders' table='[dbo].[Orders]' type='table' />
      </connection>
      <extract count='-1' enabled='true' units='records'>
        <connection class='dataengine' dbname='Data/book.tde' schema='Extract' tablename='Extract'>
          <relation name='Extract' table='[Extract].[Extract]' type='table' />
          {RECORDS}
        </connection>
      </extract>"
    ));
    let names = NameMap::from_staged(&wb, &staged());
    let binding = &names.sources["federated.book"];
    assert!(binding.fields.is_empty());
    assert_eq!(
        binding.problems,
        vec!["the data source reads no single Hyper file".to_owned()]
    );
    assert_eq!(binding.unstaged_cause, Some("tde"));
}

#[test]
fn a_live_connection_is_not_bound_and_says_why() {
    let wb = workbook(
        "<connection class='federated'>
        <named-connections>
          <named-connection caption='Db' name='db.one'>
            <connection class='sqlserver' dbname='db' server='host' />
          </named-connection>
        </named-connections>
        <relation connection='db.one' name='Orders' table='[dbo].[Orders]' type='table' />
      </connection>",
    );
    let names = NameMap::from_staged(&wb, &staged());
    let binding = &names.sources["federated.book"];
    assert!(binding.fields.is_empty());
    assert_eq!(
        binding.problems,
        vec!["the data source reads no single Hyper file".to_owned()]
    );
    assert_eq!(binding.unstaged_cause, Some("notExtract"));
}

/// The workbook of [`workbook`], with one visible worksheet showing `SUM([Amount])` from its data source.
fn with_sheet(connection: &str) -> String {
    format!(
        "<?xml version='1.0' encoding='utf-8' ?>
<workbook version='18.1' xmlns:user='http://www.tableausoftware.com/xml/user'>
  <datasources>
    <datasource caption='Book' inline='true' name='federated.book' version='18.1'>
      {connection}
      <column datatype='real' name='[Amount]' role='measure' type='quantitative' />
    </datasource>
  </datasources>
  <worksheets>
    <worksheet name='Sheet'>
      <table>
        <view>
          <datasources>
            <datasource caption='Book' name='federated.book' />
          </datasources>
          <datasource-dependencies datasource='federated.book'>
            <column datatype='real' name='[Amount]' role='measure' type='quantitative' />
            <column-instance column='[Amount]' derivation='Sum' name='[sum:Amount:qk]' pivot='key' type='quantitative' />
          </datasource-dependencies>
          <aggregation value='true' />
        </view>
        <style />
        <panes>
          <pane>
            <view>
              <breakdown value='auto' />
            </view>
            <mark class='Automatic' />
          </pane>
        </panes>
        <rows>[federated.book].[sum:Amount:qk]</rows>
        <cols />
      </table>
    </worksheet>
  </worksheets>
  <windows>
    <window class='worksheet' name='Sheet' />
  </windows>
</workbook>
"
    )
}

/// The blockers of the worksheet of [`with_sheet`], planned without a Lakehouse.
fn blockers(connection: &str) -> Vec<(String, String)> {
    let xml = with_sheet(connection);
    let raw = read(Cursor::new(xml.as_bytes()), "Book.twb", &Limits::default()).unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let names = NameMap::synthetic(&workbook);
    let planning = plan(&resolution.model, &names, &PlanOptions::default());
    let sheet = planning
        .plan
        .worksheets
        .into_iter()
        .find(|w| w.name == "Sheet")
        .unwrap();
    sheet
        .blockers
        .into_iter()
        .map(|b| (b.construct, b.message))
        .collect()
}

fn extract_on(class: &str, dbname: &str, records: &str) -> String {
    format!(
        "<connection class='federated'>
        <relation connection='db.one' name='Orders' table='[dbo].[Orders]' type='table' />
      </connection>
      <extract count='-1' enabled='true' units='records'>
        <connection class='{class}' dbname='{dbname}' schema='Extract' tablename='Extract'>
          <relation name='Extract' table='[Extract].[Extract]' type='table' />
          {records}
        </connection>
      </extract>"
    )
}

#[test]
fn a_worksheet_on_a_hyper_extract_plans() {
    // The control for the causes below: the same worksheet on a Hyper extract with records.
    assert!(blockers(&extract_on("hyper", "Data/book.hyper", RECORDS)).is_empty());
}

#[test]
fn a_worksheet_on_an_extract_in_the_older_format_names_it() {
    let found = blockers(&extract_on("dataengine", "Data/book.tde", RECORDS));
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, "unstagedSource:tde");
    assert!(
        found[0].1.contains("reads no single Hyper file"),
        "{found:?}"
    );
}

#[test]
fn a_data_engine_file_under_a_temporary_name_is_named_as_the_older_format() {
    // Tableau sometimes packages the extract under its working name; in every such workbook
    // examined the file held the older format, and the advice (save or refresh the extract in a
    // current version) is the same.
    let found = blockers(&extract_on(
        "dataengine",
        "Data/TableauTemp/0abc.tmp",
        RECORDS,
    ));
    assert_eq!(found[0].0, "unstagedSource:tde", "{found:?}");
}

#[test]
fn a_data_source_connected_directly_to_an_older_format_file_names_it() {
    let found = blockers(&format!(
        "<connection class='dataengine' dbname='Data/Datasources/book.tde' schema='Extract' tablename='Extract'>
        <relation name='Extract' table='[Extract].[Extract]' type='table' />
        {RECORDS}
      </connection>"
    ));
    assert_eq!(found[0].0, "unstagedSource:tde", "{found:?}");
}

#[test]
fn a_hyper_extract_without_metadata_records_names_it() {
    let found = blockers(&extract_on("hyper", "Data/book.hyper", ""));
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, "unstagedSource:noMetadata");
}

#[test]
fn a_live_connection_names_that_it_is_not_an_extract() {
    let found = blockers(
        "<connection class='federated'>
        <named-connections>
          <named-connection caption='Db' name='db.one'>
            <connection class='sqlserver' dbname='db' server='host' />
          </named-connection>
        </named-connections>
        <relation connection='db.one' name='Orders' table='[dbo].[Orders]' type='table' />
      </connection>",
    );
    assert_eq!(found[0].0, "unstagedSource:notExtract", "{found:?}");
}

#[test]
fn a_data_source_reading_two_hyper_files_is_named_other() {
    let found = blockers(&format!(
        "<connection class='federated'>
        <named-connections>
          <named-connection caption='One' name='hyper.one'>
            <connection class='hyper' dbname='Data/one.hyper' schema='Extract' tablename='Extract' />
          </named-connection>
          <named-connection caption='Two' name='hyper.two'>
            <connection class='hyper' dbname='Data/two.hyper' schema='Extract' tablename='Extract' />
          </named-connection>
        </named-connections>
        <relation connection='hyper.one' name='Extract' table='[Extract].[Extract]' type='table' />
        {RECORDS}
      </connection>"
    ));
    assert_eq!(found[0].0, "unstagedSource:other", "{found:?}");
}
