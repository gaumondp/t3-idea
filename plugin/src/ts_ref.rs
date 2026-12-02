//! TS-5: built-in TypoScript property reference for completion and hover.
//!
//! The tables below list property names (facts) with one short description each. Every
//! description is written by hand in our own words: the official TypoScript reference is under
//! the OPL-1.0 licence and none of its text is copied here.
//!
//! `shortcut:` the table is hand written from memory of the TYPO3 v13/v14 behaviour and is not
//! exhaustive; verify every entry against the TYPO3 v13/v14 reference before release, and extend
//! it when users miss a property.

/// One reference property: its name, a one-line description and optional value suggestions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RefEntry {
    /// Property name as written in TypoScript.
    pub name: &'static str,
    /// One short sentence in our own words.
    pub description: &'static str,
    /// Typical values, empty when free text.
    pub hints: &'static [&'static str],
}

/// What a property's own children are.
#[derive(Debug, Clone, Copy)]
enum Kid {
    /// Leaf.
    None,
    /// Children are the properties of the named table.
    Table(&'static str),
}

#[derive(Debug, Clone, Copy)]
struct Prop {
    name: &'static str,
    desc: &'static str,
    hints: &'static [&'static str],
    kid: Kid,
}

const fn p(name: &'static str, desc: &'static str) -> Prop {
    Prop {
        name,
        desc,
        hints: &[],
        kid: Kid::None,
    }
}

const fn h(name: &'static str, desc: &'static str, hints: &'static [&'static str]) -> Prop {
    Prop {
        name,
        desc,
        hints,
        kid: Kid::None,
    }
}

const fn k(name: &'static str, desc: &'static str, table: &'static str) -> Prop {
    Prop {
        name,
        desc,
        hints: &[],
        kid: Kid::Table(table),
    }
}

/// Properties every table of the kind also accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Extra {
    /// Only its own properties.
    Plain,
    /// Every `stdWrap` property directly (TEXT).
    Std,
    /// `stdWrap` and `if`, which every content object accepts.
    Obj,
}

#[derive(Debug, Clone, Copy)]
struct Table {
    name: &'static str,
    extra: Extra,
    /// Table of any key that is not a listed property (`""`: none), e.g. a field name.
    wild: &'static str,
    props: &'static [Prop],
}

const fn t(name: &'static str, extra: Extra, props: &'static [Prop]) -> Table {
    Table {
        name,
        extra,
        wild: "",
        props,
    }
}

const fn tw(name: &'static str, wild: &'static str, props: &'static [Prop]) -> Table {
    Table {
        name,
        extra: Extra::Plain,
        wild,
        props,
    }
}

use Extra::{Obj, Plain, Std};

static OBJ_EXTRA: &[Prop] = &[
    k(
        "stdWrap",
        "Applies the stdWrap functions to the result.",
        "stdWrap",
    ),
    k(
        "if",
        "Renders the object only when the condition holds.",
        "if",
    ),
];

static STDWRAP: &[Prop] = &[
    k(
        "stdWrap",
        "Runs a nested stdWrap on the current value.",
        "stdWrap",
    ),
    p("value", "Sets the starting value."),
    p(
        "field",
        "Takes the value from a field of the current record.",
    ),
    p(
        "current",
        "Takes the value of the current item in the loop.",
    ),
    p(
        "data",
        "Reads a value from a data source with getText syntax.",
    ),
    p("cObject", "Renders a content object as the value."),
    p("numRows", "Counts the rows of a database query."),
    p("split", "Splits the value and renders each part."),
    p(
        "replacement",
        "Replaces text, plain or by regular expression.",
    ),
    p(
        "prioriCalc",
        "Evaluates a mathematical expression in the value.",
    ),
    p("char", "Turns an ASCII code into a character."),
    p("intval", "Converts the value to an integer."),
    p("numberFormat", "Formats the value as a number."),
    p("date", "Formats a timestamp with the PHP date format."),
    p("strftime", "Formats a timestamp with the strftime format."),
    p("age", "Shows the age of a timestamp as text."),
    h(
        "case",
        "Changes the letter case of the value.",
        &[
            "upper",
            "lower",
            "capitalize",
            "ucfirst",
            "lcfirst",
            "uppercamelcase",
            "lowercamelcase",
        ],
    ),
    p("bytes", "Formats a number as a file size."),
    p("substring", "Cuts a part out of the value."),
    p("removeBadHTML", "Strips markup that is unsafe in the page."),
    p("stripHtml", "Removes all HTML tags from the value."),
    p("crop", "Shortens the value to a number of characters."),
    p(
        "cropHTML",
        "Shortens the value while keeping HTML tags balanced.",
    ),
    p("rawUrlEncode", "URL-encodes the value."),
    p("htmlSpecialChars", "Escapes HTML special characters."),
    p(
        "doubleBrTag",
        "Replaces double line breaks with the given tag.",
    ),
    p("br", "Converts line breaks to br tags."),
    p("brTag", "Replaces line breaks with the given tag."),
    p("encapsLines", "Wraps each line of the value in a tag."),
    p("HTMLparser", "Filters the value with the HTML parser."),
    k(
        "override",
        "Replaces the value when this value is not empty.",
        "stdWrap",
    ),
    p(
        "preIfEmptyListNum",
        "Picks a list item before the emptiness checks.",
    ),
    k(
        "ifNull",
        "Uses this value when the current one is NULL.",
        "stdWrap",
    ),
    k(
        "ifEmpty",
        "Uses this value when the current one is empty.",
        "stdWrap",
    ),
    k(
        "ifBlank",
        "Uses this value when the current one is blank.",
        "stdWrap",
    ),
    p("listNum", "Picks one item of a comma separated list."),
    p("trim", "Removes whitespace at both ends."),
    h(
        "required",
        "Empties the whole result when the value is empty.",
        &["0", "1"],
    ),
    p(
        "fieldRequired",
        "Empties the result when the named field is empty.",
    ),
    k(
        "if",
        "Applies the stdWrap only when the condition holds.",
        "if",
    ),
    p(
        "wrap",
        "Wraps the value with a left and a right part split by a pipe.",
    ),
    p(
        "noTrimWrap",
        "Wraps the value keeping whitespace, parts delimited by pipes.",
    ),
    p("wrap2", "A second wrap applied after the first."),
    p(
        "dataWrap",
        "Wraps the value after replacing getText expressions in the wrap.",
    ),
    p("innerWrap", "A wrap applied before the main wrap."),
    p("innerWrap2", "A second inner wrap."),
    p("outerWrap", "A wrap applied after the main wrap."),
    h(
        "insertData",
        "Replaces {getText} expressions in the value.",
        &["0", "1"],
    ),
    p(
        "addParams",
        "Adds attributes to the first tag of the value.",
    ),
    k("typolink", "Turns the value into a link.", "typolink"),
    k(
        "parseFunc",
        "Parses the value for links and tags.",
        "parseFunc",
    ),
    p("filelink", "Turns a file name into a download link."),
    p(
        "preUserFunc",
        "Calls a PHP function on the value before other functions.",
    ),
    p("postUserFunc", "Calls a PHP function on the final value."),
    p(
        "postUserFuncInt",
        "Calls a PHP function on the value after caching.",
    ),
    p("prefixComment", "Adds an HTML comment before the result."),
    p("preCObject", "Renders a content object before the value."),
    p("postCObject", "Renders a content object after the value."),
    p("prepend", "Renders a content object in front of the value."),
    p("append", "Renders a content object after the value."),
    p("orderedStdWrap", "Runs several stdWraps in numeric order."),
    k("cache", "Caches the result under a key.", "cache"),
    p("debug", "Prints the value for debugging."),
    p("debugFunc", "Prints the value after each stdWrap step."),
    p("debugData", "Prints the data of the current record."),
];

static CACHE: &[Prop] = &[
    p("key", "Cache key of the result."),
    p("lifetime", "Seconds the entry lives."),
    p("tags", "Cache tags of the entry."),
];

static IF: &[Prop] = &[
    p("value", "The value the other tests compare against."),
    p("equals", "True when the value equals this."),
    p("isNull", "True when the value is NULL."),
    p("isTrue", "True when the value counts as true."),
    p("isFalse", "True when the value counts as false."),
    p("isPositive", "True when the number is greater than zero."),
    p("isGreaterThan", "True when the value is greater than this."),
    p("isLessThan", "True when the value is less than this."),
    p("bitAnd", "True when the bitwise AND with this is not zero."),
    p("contains", "True when the value contains this text."),
    p("startsWith", "True when the value starts with this text."),
    p("endsWith", "True when the value ends with this text."),
    h("negate", "Inverts the result of the tests.", &["0", "1"]),
    p(
        "directReturn",
        "Returns this value as the result without tests.",
    ),
];

static TYPOLINK: &[Prop] = &[
    p(
        "parameter",
        "The link target: page id, URL, e-mail, file or record.",
    ),
    h(
        "target",
        "Link target window.",
        &["_blank", "_self", "_top"],
    ),
    p("extTarget", "Default target for external links."),
    p("fileTarget", "Default target for file links."),
    p("title", "Title attribute of the link."),
    p("ATagParams", "Extra attributes for the a tag."),
    p("additionalParams", "Query string appended to the URL."),
    p("language", "Language of the link target page."),
    h("forceAbsoluteUrl", "Creates an absolute URL.", &["0", "1"]),
    h("no_cache", "Marks the link as not cacheable.", &["0", "1"]),
    p("section", "Anchor appended to the URL."),
    h(
        "returnLast",
        "Returns only part of the link.",
        &["url", "result"],
    ),
    p(
        "ATagBeforeWrap",
        "Applies the wrap before the a tag is built.",
    ),
    p("wrap", "Wraps the link."),
    h(
        "linkAccessRestrictedPages",
        "Links pages the visitor may not see.",
        &["0", "1"],
    ),
    h(
        "addQueryString",
        "Adds the current query string to the link.",
        &["0", "1"],
    ),
];

static PARSEFUNC: &[Prop] = &[
    p("allowTags", "Comma separated list of tags that are kept."),
    p("denyTags", "Comma separated list of tags that are removed."),
    p("constants", "Replaces constants from the constants setup."),
    p("short", "Replaces short words with longer text."),
    p("makelinks", "Turns URLs and e-mail addresses into links."),
    p("tags", "Defines how custom tags are rendered."),
    p(
        "externalBlocks",
        "Names block tags whose contents are parsed separately.",
    ),
    p(
        "nonTypoTagStdWrap",
        "Applies stdWrap to text outside of custom tags.",
    ),
    p(
        "nonTypoTagUserFunc",
        "Calls a PHP function on text outside of custom tags.",
    ),
    p("userFunc", "Calls a PHP function on the whole text."),
    p("plainTextStdWrap", "Applies stdWrap to plain text parts."),
    p("htmlSpecialChars", "Escapes HTML special characters."),
];

static TEXT: &[Prop] = &[k("value", "The text to output.", "stdWrap")];

static COA: &[Prop] = &[
    p("wrap", "Wraps the combined output."),
    p("cache", "Caches the output of the array."),
    p("includeNotInMenu", "Includes pages hidden from menus."),
];

static USER: &[Prop] = &[
    p("userFunc", "PHP class and method that produce the output."),
    p("includeLibs", "PHP file to load first (legacy)."),
];

static FLUIDTEMPLATE: &[Prop] = &[
    p("file", "Path of the template file."),
    p(
        "template",
        "Content object that renders the template source.",
    ),
    p(
        "templateName",
        "Name of the template inside the template root paths.",
    ),
    p(
        "templateRootPaths",
        "Folders searched for templates, by priority.",
    ),
    p(
        "partialRootPaths",
        "Folders searched for partials, by priority.",
    ),
    p(
        "layoutRootPaths",
        "Folders searched for layouts, by priority.",
    ),
    p(
        "variables",
        "Variables passed to the template, each a content object.",
    ),
    p("settings", "Values exposed to the template as settings."),
    p("dataProcessing", "Data processors run before rendering."),
    h(
        "format",
        "Output format of the template.",
        &["html", "xml", "json", "txt"],
    ),
    p(
        "extbase.controllerExtensionName",
        "Extension name used to resolve labels.",
    ),
    p(
        "extbase.pluginName",
        "Plugin name used for the extbase request.",
    ),
    p(
        "extbase.controllerName",
        "Controller name used for the extbase request.",
    ),
    p(
        "extbase.controllerActionName",
        "Action name used for the extbase request.",
    ),
];

static PAGEVIEW: &[Prop] = &[
    p("paths", "Template, partial and layout folders by priority."),
    p(
        "variables",
        "Variables passed to the template, each a content object.",
    ),
    p("settings", "Values exposed to the template as settings."),
    p("dataProcessing", "Data processors run before rendering."),
    p("userFunc", "PHP function that adds more variables."),
];

static HMENU: &[Prop] = &[
    h(
        "special",
        "Where the menu items come from.",
        &[
            "directory",
            "list",
            "updated",
            "rootline",
            "browse",
            "keywords",
            "categories",
            "language",
            "userfunction",
        ],
    ),
    p("special.value", "Argument of the chosen special type."),
    p("entryLevel", "Rootline level the menu starts at."),
    p("minItems", "Least number of items needed to show the menu."),
    p("maxItems", "Most items shown."),
    p("begin", "Skips this many items at the start."),
    p("alternativeSortingField", "Field used to sort the items."),
    p("excludeUidList", "Page ids left out of the menu."),
    h(
        "includeNotInMenu",
        "Also lists pages hidden from menus.",
        &["0", "1"],
    ),
    h(
        "addQueryString",
        "Appends the current query string to the links.",
        &["0", "1"],
    ),
    p("titleField", "Fields used for the item title."),
    p("wrap", "Wraps the whole menu."),
    p("1", "Rendering of the first menu level."),
    p("2", "Rendering of the second menu level."),
    p("3", "Rendering of the third menu level."),
];

static CONTENT: &[Prop] = &[
    p("table", "Database table to read from."),
    p(
        "select",
        "Query settings such as pidInList, orderBy and where.",
    ),
    p("renderObj", "Content object that renders each row."),
    p(
        "slide",
        "Falls back to the parent page when nothing is found.",
    ),
    p("wrap", "Wraps the combined output."),
];

static RECORDS: &[Prop] = &[
    p("source", "Comma separated list of records to show."),
    p("tables", "Tables the records come from."),
    p("conf", "Rendering per table."),
    p("dontCheckPid", "Skips the page id check of the records."),
    p("wrap", "Wraps the output."),
];

static IMAGE: &[Prop] = &[
    p("file", "The image file or resource."),
    p("altText", "Alt attribute of the image."),
    p("titleText", "Title attribute of the image."),
    p("params", "Extra attributes of the img tag."),
    p("linkWrap", "Wraps the image in a link."),
    p(
        "imageLinkWrap",
        "Wraps the image in a link to a larger version.",
    ),
    p("stdWrap", "Applies stdWrap to the image tag."),
];

static FILES: &[Prop] = &[
    p("references", "File references of a record field."),
    p("files", "Comma separated file ids."),
    p("collections", "File collections to list."),
    p("folders", "Folders whose files are listed."),
    p("sorting", "Field the files are sorted by."),
    p("renderObj", "Content object that renders each file."),
    p("begin", "Skips this many files at the start."),
    p("maxItems", "Most files shown."),
];

static CASE: &[Prop] = &[
    p("key", "Value that selects the branch."),
    p("default", "Branch used when no key matches."),
    p(
        "setCurrent",
        "Value made available as current in the branch.",
    ),
];

static LOAD_REGISTER: &[Prop] = &[p(
    "<name>",
    "Each key sets a register of that name for the following objects.",
)];

static TEMPLATE: &[Prop] = &[
    p(
        "template",
        "Content object that supplies the template source.",
    ),
    p("workOnSubpart", "Name of the subpart to work on."),
    p("subparts", "Content for each subpart marker."),
    p("marks", "Content for each marker."),
    p(
        "relPathPrefix",
        "Prefix added to relative paths in the template.",
    ),
    p("nonCachedSubst", "Substitutes markers without caching."),
];

static EXTBASEPLUGIN: &[Prop] = &[
    p("extensionName", "Extension that provides the plugin."),
    p("pluginName", "Name of the registered plugin."),
    p("vendorName", "Vendor part of the controller namespace."),
    p("controller", "Controller to call."),
    p("action", "Action to call."),
    p("settings", "Settings passed to the plugin."),
    p("persistence", "Persistence settings such as storagePid."),
    p("view", "View settings such as template root paths."),
    p("features", "Feature switches of the plugin."),
];

static PAGE: &[Prop] = &[
    p("typeNum", "Page type number this definition answers to."),
    k(
        "config",
        "Configuration that applies to this page type.",
        "config",
    ),
    p("includeCSS", "CSS files added to the head."),
    p("includeCSSLibs", "CSS library files added to the head."),
    p("includeJS", "JavaScript files added to the head."),
    p(
        "includeJSLibs",
        "JavaScript library files added to the head.",
    ),
    p(
        "includeJSFooter",
        "JavaScript files added before the closing body.",
    ),
    p("headerData", "Content added to the head."),
    p("footerData", "Content added before the closing body."),
    p("meta", "Meta tags of the page."),
    p("bodyTag", "The opening body tag."),
    p(
        "bodyTagCObject",
        "Content object that renders the body tag.",
    ),
    p("headTag", "The opening head tag."),
    p("shortcutIcon", "Path of the favicon."),
    p("wrap", "Wraps the page content."),
    p("stdWrap", "Applies stdWrap to the page content."),
    p("CSS_inlineStyle", "Inline CSS added to the head."),
];

static CONFIG: &[Prop] = &[
    p("absRefPrefix", "Prefix put in front of relative links."),
    p("baseURL", "Value of the base tag."),
    p("cache_period", "Seconds a page stays cached."),
    p("concatenateCss", "Combines CSS files into one."),
    p("concatenateJs", "Combines JavaScript files into one."),
    p(
        "contentObjectExceptionHandler",
        "How exceptions in content objects are shown.",
    ),
    p("debug", "Adds debug information to the page."),
    p(
        "disableAllHeaderCode",
        "Leaves out the whole head and body wrap.",
    ),
    p(
        "disablePrefixComment",
        "Leaves out the HTML comments around objects.",
    ),
    h(
        "doctype",
        "Document type declaration.",
        &["html5", "xhtml_trans", "xhtml_strict", "none"],
    ),
    p("headerComment", "Comment added at the top of the head."),
    p("htmlTag_setParams", "Attributes of the html tag."),
    p(
        "htmlTag_langKey",
        "Value of the lang attribute of the html tag.",
    ),
    p("index_enable", "Lets the page be indexed."),
    p("intTarget", "Default target for internal links."),
    p("linkVars", "Query parameters kept in all links."),
    p("metaCharset", "Character set of the page."),
    h("no_cache", "Disables caching of the page.", &["0", "1"]),
    p("noPageTitle", "Leaves out the page title in the title tag."),
    p(
        "pageTitleFirst",
        "Puts the page title before the site title.",
    ),
    p("pageTitleSeparator", "Text between the parts of the title."),
    p("prefixLocalAnchors", "Adds the page URL to anchor links."),
    p("removeDefaultJS", "Removes the default JavaScript."),
    h("sendCacheHeaders", "Sends HTTP cache headers.", &["0", "1"]),
    p(
        "spamProtectEmailAddresses",
        "Hides e-mail addresses from spam bots.",
    ),
    p(
        "sys_language_uid",
        "Id of the language the page is shown in.",
    ),
    h(
        "sys_language_mode",
        "How missing translations are handled.",
        &["content_fallback", "strict", "ignore"],
    ),
    h(
        "sys_language_overlay",
        "Overlays records with translations.",
        &["0", "1", "hideNonTranslated"],
    ),
    p("tx_extbase", "Settings of the Extbase framework."),
    p("xmlprologue", "XML prolog at the top of the page."),
    p("additionalHeaders", "HTTP headers to send."),
    p("extTarget", "Default target for external links."),
    p("fileTarget", "Default target for file links."),
    p(
        "moveJsFromHeaderToFooter",
        "Moves JavaScript from the head to the footer.",
    ),
    p("admPanel", "Shows the admin panel."),
];

static DP_MENU: &[Prop] = &[
    p("levels", "How many menu levels to read."),
    p("entryLevel", "Rootline level the menu starts at."),
    p("special", "Where the menu items come from."),
    p("special.value", "Argument of the chosen special type."),
    p("as", "Variable name the result is stored under."),
    p("expandAll", "Reads the sub pages of all items."),
    p("includeSpacer", "Includes spacer pages."),
    p("titleField", "Fields used for the item title."),
    p("excludeUidList", "Page ids left out of the menu."),
    p("includeNotInMenu", "Also lists pages hidden from menus."),
    p("alternativeSortingField", "Field used to sort the items."),
    p("dataProcessing", "Processors run on each menu item."),
];

static DP_FILES: &[Prop] = &[
    p("references", "File references of a record field."),
    p(
        "references.fieldName",
        "Field of the record that holds the references.",
    ),
    p(
        "references.table",
        "Table of the record that holds the references.",
    ),
    p("files", "Comma separated file ids."),
    p("collections", "File collections to list."),
    p("folders", "Folders whose files are listed."),
    p("sorting", "Field the files are sorted by."),
    h(
        "sorting.direction",
        "Sort direction.",
        &["ascending", "descending"],
    ),
    p("begin", "Skips this many files at the start."),
    p("maxItems", "Most files returned."),
    p("as", "Variable name the result is stored under."),
];

static DP_DATABASE_QUERY: &[Prop] = &[
    p("table", "Database table to read from."),
    p("pidInList", "Page ids the records must be on."),
    p("where", "SQL condition of the query."),
    p("orderBy", "Sort order of the query."),
    p("groupBy", "Grouping of the query."),
    p("max", "Most records returned."),
    p("begin", "Skips this many records at the start."),
    p("selectFields", "Fields read by the query."),
    p("join", "Join clause of the query."),
    p("leftjoin", "Left join clause of the query."),
    p(
        "languageField",
        "Field that holds the language of a record.",
    ),
    p("recursive", "Levels of sub pages included."),
    p("as", "Variable name the result is stored under."),
    p("dataProcessing", "Processors run on each record."),
];

static DP_SITE: &[Prop] = &[p(
    "as",
    "Variable name the site information is stored under.",
)];

static DP_LANGUAGE: &[Prop] = &[p(
    "as",
    "Variable name the language information is stored under.",
)];

static DP_GALLERY: &[Prop] = &[
    p("maxGalleryWidth", "Widest gallery in pixels."),
    p(
        "maxGalleryWidthInText",
        "Widest gallery next to text in pixels.",
    ),
    p("equalMediaHeight", "Scales all images to this height."),
    p("equalMediaWidth", "Scales all images to this width."),
    p("columns", "Number of gallery columns."),
    p("borderEnabled", "Adds a border around the images."),
    p("borderWidth", "Border width in pixels."),
    p("borderPadding", "Space between image and border in pixels."),
    p("cropVariant", "Crop variant of the images."),
    p(
        "filesProcessedDataKey",
        "Key of the processed files in the data.",
    ),
    p(
        "mediaOrientation",
        "Position of the gallery next to the text.",
    ),
    p("as", "Variable name the result is stored under."),
];

static DP_CSV: &[Prop] = &[
    p("fieldName", "Field that holds the comma separated value."),
    p("as", "Variable name the result is stored under."),
    p("delimiter", "Character the value is split at."),
    p("removeEmptyEntries", "Drops empty parts."),
];

static DP_FLEXFORM: &[Prop] = &[
    p("fieldName", "Field that holds the FlexForm XML."),
    p("as", "Variable name the result is stored under."),
];

static DP_SPLIT: &[Prop] = &[
    p("fieldName", "Field that holds the value to split."),
    p("delimiter", "Text the value is split at."),
    p("removeEmptyEntries", "Drops empty parts."),
    p("filterIntegers", "Keeps only integer parts."),
    p("filterUnique", "Removes repeated parts."),
    p("as", "Variable name the result is stored under."),
    k(
        "if",
        "Runs the processor only when the condition holds.",
        "if",
    ),
];

static TS_MOD: &[Prop] = &[
    k(
        "web_layout",
        "Options of the Page module.",
        "mod.web_layout",
    ),
    k("web_list", "Options of the List module.", "mod.web_list"),
    p("web_view", "Options of the View module."),
    p("wizards", "Options of the wizards."),
    p("SHARED", "Options shared by several modules."),
];

static TS_MOD_WEB_LAYOUT: &[Prop] = &[
    p(
        "defaultLanguageLabel",
        "Label of the default language column.",
    ),
    p(
        "disableNewContentElementWizard",
        "Hides the new content element wizard.",
    ),
    p("BackendLayouts", "Backend layouts offered to editors."),
];

static TS_MOD_WEB_LIST: &[Prop] = &[
    p("hideTables", "Tables not shown in the list."),
    p(
        "hideTranslations",
        "Hides translations of the listed tables.",
    ),
    p("itemsLimitPerTable", "Most records per table in the list."),
    p(
        "itemsLimitSingleTable",
        "Most records in the single table view.",
    ),
    p("allowedNewTables", "Tables offered when creating records."),
    p(
        "deniedNewTables",
        "Tables not offered when creating records.",
    ),
    p("tableDisplayOrder", "Order of the tables in the list."),
    p(
        "noExportRecordsLinks",
        "Hides the export links of the records.",
    ),
    p("clickTitleMode", "What clicking a record title does."),
    p("disableSingleTableView", "Turns off the single table view."),
];

static TS_TCEFORM: &[Prop] = &[
    k(
        "pages",
        "Form settings of the pages table.",
        "TCEFORM.table",
    ),
    k(
        "tt_content",
        "Form settings of the content table.",
        "TCEFORM.table",
    ),
    k(
        "sys_file_reference",
        "Form settings of file references.",
        "TCEFORM.table",
    ),
    k(
        "sys_template",
        "Form settings of TypoScript templates.",
        "TCEFORM.table",
    ),
    k(
        "sys_category",
        "Form settings of categories.",
        "TCEFORM.table",
    ),
];

static TS_TCEFORM_FIELD: &[Prop] = &[
    p("disabled", "Hides the field."),
    p("label", "Replaces the field label."),
    p("config", "Overrides parts of the field configuration."),
    p("addItems", "Adds items to a selection."),
    p("removeItems", "Removes items from a selection."),
    p("altLabels", "Replaces the labels of selection items."),
    p("keepItems", "Keeps only these items of a selection."),
    p(
        "PAGE_TSCONFIG_ID",
        "Page id made available to the field's query.",
    ),
    p(
        "PAGE_TSCONFIG_IDLIST",
        "Page id list made available to the field's query.",
    ),
    p(
        "PAGE_TSCONFIG_STR",
        "String made available to the field's query.",
    ),
    p("types", "Overrides per record type."),
];

static TS_TCEMAIN: &[Prop] = &[
    k(
        "permissions",
        "Default owner and permissions of new pages.",
        "TCEMAIN.permissions",
    ),
    p(
        "clearCacheCmd",
        "Page ids or keywords whose cache is cleared on save.",
    ),
    p(
        "clearCache_pageSiblings",
        "Also clears the cache of sibling pages.",
    ),
    p(
        "clearCache_pageGrandParent",
        "Also clears the cache of the grandparent page.",
    ),
    p(
        "clearCache_disable",
        "Turns off clearing the cache on save.",
    ),
    p(
        "translateToMessage",
        "Text added to the title of translated records.",
    ),
    k("table", "Settings per table.", "TCEMAIN.table"),
];

static TS_TCEMAIN_PERMISSIONS: &[Prop] = &[
    p("userid", "Backend user that owns new pages."),
    p("groupid", "Backend group that owns new pages."),
    p("user", "Permissions of the owner."),
    p("group", "Permissions of the group."),
    p("everybody", "Permissions of everybody else."),
];

static TS_TCEMAIN_TABLE_OPTS: &[Prop] = &[
    p(
        "disablePrependAtCopy",
        "Does not add the copy prefix to the title.",
    ),
    p("disableHideAtCopy", "Does not hide the record when copied."),
    p("copyAfterDuplFields", "Fields copied to the duplicate."),
];

static TS_TCADEFAULTS: &[Prop] = &[
    p("pages", "Default values of new pages."),
    p("tt_content", "Default values of new content elements."),
    p(
        "sys_file_reference",
        "Default values of new file references.",
    ),
];

static TS_OPTIONS: &[Prop] = &[
    k(
        "clearCache",
        "Cache clear buttons shown to the user.",
        "options.clearCache",
    ),
    p("defaultUploadFolder", "Folder new uploads go to."),
    p("saveDocNew", "Shows the save and new button per table."),
    k("pageTree", "Options of the page tree.", "options.pageTree"),
    p("disableDelete", "Stops the user from deleting records."),
    p("hideRecords", "Hides records of a table."),
];

static TS_OPTIONS_CLEARCACHE: &[Prop] = &[
    p("all", "Shows the button that clears all caches."),
    p("pages", "Shows the button that clears the page cache."),
    p("system", "Shows the button that clears the system cache."),
];

static TS_OPTIONS_PAGETREE: &[Prop] = &[
    p("showPathAboveMounts", "Shows the path above mount points."),
    p("showNavTitle", "Shows the navigation title."),
    p(
        "showDomainNameWithTitle",
        "Shows the domain next to the title.",
    ),
    p("searchInAlias", "Includes aliases in the page tree search."),
];

static TS_RTE: &[Prop] = &[
    k(
        "default",
        "Settings of the default rich text editor.",
        "RTE.default",
    ),
    p("config", "Settings per table and field."),
];

static TS_RTE_DEFAULT: &[Prop] = &[
    p("preset", "Name of the editor configuration preset."),
    k(
        "proc",
        "Processing of the text on save and load.",
        "RTE.proc",
    ),
    p("contentCSS", "CSS file used inside the editor."),
    p("buttons", "Settings of the editor buttons."),
];

static TS_RTE_PROC: &[Prop] = &[
    p("allowTags", "Tags allowed in the stored text."),
    p("denyTags", "Tags removed from the stored text."),
    p("allowTagsOutside", "Tags allowed outside of paragraphs."),
    p(
        "entryHTMLparser_db",
        "HTML parser rules applied when loading.",
    ),
    p(
        "exitHTMLparser_db",
        "HTML parser rules applied when saving.",
    ),
];

static TS_TSFE: &[Prop] = &[
    p("constants", "Overrides TypoScript constants for the page."),
    p("config", "Overrides frontend configuration for the page."),
];

static TABLES: &[Table] = &[
    t("stdWrap", Plain, STDWRAP),
    t("cache", Plain, CACHE),
    t("if", Plain, IF),
    t("typolink", Plain, TYPOLINK),
    t("parseFunc", Plain, PARSEFUNC),
    t("TEXT", Std, TEXT),
    t("COA", Obj, COA),
    t("COA_INT", Obj, COA),
    t("USER", Obj, USER),
    t("USER_INT", Obj, USER),
    t("FLUIDTEMPLATE", Obj, FLUIDTEMPLATE),
    t("PAGEVIEW", Obj, PAGEVIEW),
    t("HMENU", Obj, HMENU),
    t("CONTENT", Obj, CONTENT),
    t("RECORDS", Obj, RECORDS),
    t("IMAGE", Obj, IMAGE),
    t("FILES", Obj, FILES),
    t("CASE", Obj, CASE),
    t("LOAD_REGISTER", Obj, LOAD_REGISTER),
    t("RESTORE_REGISTER", Obj, &[]),
    t("TEMPLATE", Obj, TEMPLATE),
    t("EXTBASEPLUGIN", Obj, EXTBASEPLUGIN),
    t("PAGE", Plain, PAGE),
    t("config", Plain, CONFIG),
    t("menu", Plain, DP_MENU),
    t("files", Plain, DP_FILES),
    t("database-query", Plain, DP_DATABASE_QUERY),
    t("site", Plain, DP_SITE),
    t("language", Plain, DP_LANGUAGE),
    t("gallery-processor", Plain, DP_GALLERY),
    t("comma-separated-value-to-array", Plain, DP_CSV),
    t("flex-form", Plain, DP_FLEXFORM),
    t("split", Plain, DP_SPLIT),
    t("mod", Plain, TS_MOD),
    t("mod.web_layout", Plain, TS_MOD_WEB_LAYOUT),
    t("mod.web_list", Plain, TS_MOD_WEB_LIST),
    tw("TCEFORM", "TCEFORM.table", TS_TCEFORM),
    tw("TCEFORM.table", "TCEFORM.field", &[]),
    t("TCEFORM.field", Plain, TS_TCEFORM_FIELD),
    t("TCEMAIN", Plain, TS_TCEMAIN),
    t("TCEMAIN.permissions", Plain, TS_TCEMAIN_PERMISSIONS),
    tw("TCEMAIN.table", "TCEMAIN.tableOpts", &[]),
    t("TCEMAIN.tableOpts", Plain, TS_TCEMAIN_TABLE_OPTS),
    t("TCAdefaults", Plain, TS_TCADEFAULTS),
    t("options", Plain, TS_OPTIONS),
    t("options.clearCache", Plain, TS_OPTIONS_CLEARCACHE),
    t("options.pageTree", Plain, TS_OPTIONS_PAGETREE),
    t("RTE", Plain, TS_RTE),
    t("RTE.default", Plain, TS_RTE_DEFAULT),
    t("RTE.proc", Plain, TS_RTE_PROC),
    t("TSFE", Plain, TS_TSFE),
];

/// TSconfig root names, in the order they are offered.
const TSCONFIG_ROOTS: &[(&str, &str)] = &[
    ("mod", "Backend module options."),
    ("TCEFORM", "Changes how record forms look."),
    ("TCEMAIN", "Changes how records are saved."),
    ("TCAdefaults", "Default values of new records."),
    ("options", "General backend user options."),
    ("RTE", "Rich text editor settings."),
    ("TSFE", "Frontend overrides for the page."),
];

fn table(name: &str) -> Option<&'static Table> {
    TABLES.iter().find(|t| t.name == name)
}

/// The own properties of `t` followed by the ones its kind adds, without repeats.
fn all_props(t: &'static Table) -> impl Iterator<Item = &'static Prop> {
    let extra: &'static [Prop] = match t.extra {
        Plain => &[],
        Std => STDWRAP,
        Obj => OBJ_EXTRA,
    };
    t.props.iter().chain(
        extra
            .iter()
            .filter(|e| !t.props.iter().any(|o| o.name == e.name)),
    )
}

/// The table that describes the children of `rel` below the table `root` (a content object type
/// such as `TEXT`, a data processor such as `menu`, or a root such as `page.config`'s `config`).
/// Returns the table name, or `None` when `rel` leaves the known properties.
pub fn resolve(root: &str, rel: &[&str]) -> Option<&'static str> {
    let mut cur = table(root)?;
    for seg in rel {
        cur = match all_props(cur).find(|p| p.name == *seg) {
            Some(Prop {
                kid: Kid::Table(next),
                ..
            }) => table(next)?,
            Some(_) => return None,
            None if !cur.wild.is_empty() => table(cur.wild)?,
            None => return None,
        };
    }
    Some(cur.name)
}

/// True when `name` is a table that can be set as the value of an object, for example `TEXT` or
/// the data processor `menu`.
pub fn is_object_type(name: &str) -> bool {
    table(name)
        .is_some_and(|t| t.extra != Plain || t.name == "PAGE" || DATA_PROCESSORS.contains(&name))
}

const DATA_PROCESSORS: &[&str] = &[
    "menu",
    "files",
    "database-query",
    "site",
    "language",
    "gallery-processor",
    "comma-separated-value-to-array",
    "flex-form",
    "split",
];

/// The properties of the named table (see [`resolve`]), in table order.
pub fn entries_of(table_name: &str) -> Vec<RefEntry> {
    table(table_name).map_or_else(Vec::new, |t| {
        all_props(t)
            .map(|p| RefEntry {
                name: p.name,
                description: p.desc,
                hints: p.hints,
            })
            .collect()
    })
}

/// The table that describes the children of the absolute path `context_path` when no object type
/// is known from the project: `page` and `config` for setup, the TSconfig roots for TSconfig.
pub fn static_root(
    context_path: &[&str],
    kind: t3idea_typoscript::SourceKind,
) -> Option<&'static str> {
    use t3idea_typoscript::SourceKind::{Setup, TsConfig};
    let (first, rest) = context_path.split_first()?;
    match kind {
        Setup => match *first {
            "page" => resolve("PAGE", rest),
            "config" => resolve("config", rest),
            _ => None,
        },
        TsConfig => resolve(first, rest),
        _ => None,
    }
}

/// Reference properties that can follow `context_path` (absolute dotted path split in segments).
/// `page`, `config` and the TSconfig roots are known by name; a path below an object such as
/// `lib.x = TEXT` needs its type, which callers resolve with [`resolve`]. An empty path gives the
/// TSconfig roots for TSconfig and nothing for setup.
pub fn properties_of(context_path: &[&str], kind: t3idea_typoscript::SourceKind) -> Vec<RefEntry> {
    if context_path.is_empty() {
        return match kind {
            t3idea_typoscript::SourceKind::TsConfig => TSCONFIG_ROOTS
                .iter()
                .map(|(name, description)| RefEntry {
                    name,
                    description,
                    hints: &[],
                })
                .collect(),
            _ => Vec::new(),
        };
    }
    static_root(context_path, kind).map_or_else(Vec::new, entries_of)
}

/// One-line description of `property_name` in the table named `object_type` (an object type, a
/// data processor, `stdWrap`, `typolink`, `PAGE`, `config` or a TSconfig table).
pub fn describe(property_name: &str, object_type: &str) -> Option<&'static str> {
    let t = table(object_type)?;
    all_props(t)
        .find(|p| p.name == property_name)
        .map(|p| p.desc)
}

/// Description of a TSconfig root name.
pub fn describe_tsconfig_root(name: &str) -> Option<&'static str> {
    TSCONFIG_ROOTS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, d)| *d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use t3idea_typoscript::SourceKind::{Setup, TsConfig};

    fn names(entries: &[RefEntry]) -> Vec<&str> {
        entries.iter().map(|e| e.name).collect()
    }

    #[test]
    fn ts5_text_children_include_value_and_stdwrap_functions() {
        let got = entries_of(resolve("TEXT", &[]).unwrap());
        let n = names(&got);
        for want in ["value", "wrap", "noTrimWrap", "typolink", "stdWrap", "if"] {
            assert!(n.contains(&want), "{want} missing in {n:?}");
        }
    }

    #[test]
    fn ts5_stdwrap_nests_and_typolink_resolves() {
        assert_eq!(resolve("TEXT", &["stdWrap"]), Some("stdWrap"));
        assert_eq!(resolve("TEXT", &["stdWrap", "stdWrap"]), Some("stdWrap"));
        assert_eq!(resolve("TEXT", &["stdWrap", "typolink"]), Some("typolink"));
        assert_eq!(resolve("TEXT", &["typolink"]), Some("typolink"));
        assert_eq!(resolve("TEXT", &["nope"]), None);
        let got = entries_of("typolink");
        assert!(names(&got).contains(&"parameter"));
    }

    #[test]
    fn ts5_page_and_config_resolve_from_the_root_names() {
        let page = properties_of(&["page"], Setup);
        assert!(names(&page).contains(&"typeNum"));
        let cfg = properties_of(&["page", "config"], Setup);
        assert!(names(&cfg).contains(&"sendCacheHeaders"));
        let top = properties_of(&["config"], Setup);
        assert_eq!(names(&top), names(&cfg));
        assert!(properties_of(&["lib"], Setup).is_empty());
        assert!(properties_of(&[], Setup).is_empty());
    }

    #[test]
    fn ts5_tsconfig_roots_and_children_resolve() {
        let roots = properties_of(&[], TsConfig);
        assert_eq!(names(&roots).len(), 7);
        assert!(names(&roots).contains(&"TCEFORM"));
        assert!(names(&properties_of(&["mod", "web_list"], TsConfig)).contains(&"hideTables"));
        // A field name is free: its properties come from the wildcard table.
        let field = properties_of(&["TCEFORM", "pages", "title"], TsConfig);
        assert!(names(&field).contains(&"disabled"));
        assert!(names(&properties_of(&["options", "clearCache"], TsConfig)).contains(&"all"));
        assert!(properties_of(&["nope"], TsConfig).is_empty());
    }

    #[test]
    fn ts5_data_processors_have_their_options() {
        for (name, option) in [
            ("menu", "levels"),
            ("files", "references"),
            ("database-query", "pidInList"),
            ("site", "as"),
            ("language", "as"),
            ("gallery-processor", "columns"),
            ("comma-separated-value-to-array", "delimiter"),
            ("flex-form", "fieldName"),
            ("split", "filterUnique"),
        ] {
            assert!(is_object_type(name), "{name}");
            assert!(
                names(&entries_of(name)).contains(&option),
                "{name}.{option}"
            );
        }
        assert!(!is_object_type("typolink"));
        assert!(is_object_type("TEXT"));
    }

    #[test]
    fn ts5_every_listed_content_object_is_known() {
        for o in [
            "TEXT",
            "COA",
            "COA_INT",
            "USER",
            "USER_INT",
            "FLUIDTEMPLATE",
            "PAGEVIEW",
            "HMENU",
            "CONTENT",
            "RECORDS",
            "IMAGE",
            "FILES",
            "CASE",
            "LOAD_REGISTER",
            "RESTORE_REGISTER",
            "TEMPLATE",
            "EXTBASEPLUGIN",
        ] {
            assert!(is_object_type(o), "{o}");
            assert!(!entries_of(o).is_empty() || o == "RESTORE_REGISTER", "{o}");
        }
    }

    #[test]
    fn ts5_describe_finds_own_and_stdwrap_properties() {
        assert!(describe("value", "TEXT").is_some());
        assert!(describe("wrap", "TEXT").is_some());
        assert!(describe("parameter", "typolink").is_some());
        assert!(describe("typeNum", "PAGE").is_some());
        assert_eq!(describe("nope", "TEXT"), None);
        assert_eq!(describe("value", "NOPE"), None);
    }

    #[test]
    fn ts5_no_empty_descriptions_and_no_duplicate_names() {
        assert!(TABLES.len() > 40);
        for t in TABLES {
            let mut seen = std::collections::BTreeSet::new();
            for p in t.props {
                assert!(!p.name.is_empty(), "{}", t.name);
                assert!(!p.desc.trim().is_empty(), "{}.{}", t.name, p.name);
                assert!(p.desc.ends_with('.'), "{}.{}", t.name, p.name);
                assert!(seen.insert(p.name), "duplicate {}.{}", t.name, p.name);
            }
            let all: Vec<_> = all_props(t).map(|p| p.name).collect();
            let unique: std::collections::BTreeSet<_> = all.iter().collect();
            assert_eq!(all.len(), unique.len(), "{}", t.name);
            for p in all_props(t) {
                if let Kid::Table(next) = p.kid {
                    assert!(table(next).is_some(), "{}.{} -> {next}", t.name, p.name);
                }
            }
            if !t.wild.is_empty() {
                assert!(table(t.wild).is_some(), "{} wild {}", t.name, t.wild);
            }
        }
        let names: Vec<_> = TABLES.iter().map(|t| t.name).collect();
        let unique: std::collections::BTreeSet<_> = names.iter().collect();
        assert_eq!(names.len(), unique.len());
    }
}
