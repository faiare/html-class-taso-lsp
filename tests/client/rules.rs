//! 機能ごとの決まり。相手の宣言した機能だけを使い、型では表せない決まりを守っているか。
//!
//! 型との照合は [`taso_lsp_testing::spec`] が、先に済ませる。

use serde_json::{Value, json};
use taso_lsp_testing::spec::{
    Answered, Checked, at_path, ensure, includes, is_supported, list, position,
};

/// 相手の宣言した機能だけを使い、型では表せない決まりを守っているか。
pub fn check_use(answered: &Answered) -> Checked {
    let Answered {
        method,
        params,
        result,
        capabilities,
    } = *answered;
    let document = &capabilities["textDocument"];
    match method {
        "initialize" => check_announced(&result["capabilities"], capabilities),
        "textDocument/definition" => {
            let has_links = list(result).any(|link| link.get("targetUri").is_some());
            ensure(
                !has_links || document["definition"]["linkSupport"] == true,
                "LocationLink を受け取れない",
            )
        }
        "textDocument/hover" => {
            check_markup(&result["contents"], &document["hover"]["contentFormat"])
        }
        "textDocument/completion" => {
            let items = result.get("items").unwrap_or(result);
            let defaults = &document["completion"]["completionList"];
            for name in list(&json!(["itemDefaults", "applyKind"])) {
                let name = name.as_str().unwrap();
                let support = if name == "applyKind" {
                    "applyKindSupport"
                } else {
                    name
                };
                ensure(
                    result.get(name).is_none() || is_supported(defaults, support),
                    name,
                )?;
            }
            list(items).try_for_each(|item| {
                check_item(item, &document["completion"])?;
                check_replaced(item, &params["position"])
            })
        }
        _ => Ok(()),
    }
}

fn check_announced(announced: &Value, capabilities: &Value) -> Checked {
    let accepted = &capabilities["general"]["positionEncodings"];
    let encoding = &announced["positionEncoding"];
    ensure(
        encoding.is_null() || encoding == "utf-16" || includes(accepted, encoding),
        "相手の受け付けない positionEncoding",
    )?;
    ensure(
        announced["workspace"].get("workspaceFolders").is_none()
            || at_path(capabilities, "workspace.workspaceFolders") == true,
        "作業フォルダーを扱わない相手に、足し引きを知らせるように頼んだ",
    )
}

/// `accepted` は、相手の受け取れる形式。書いていないときの決まりは仕様にないので、装飾のない
/// `plaintext` だけを使うものとする。
fn check_markup(markup: &Value, accepted: &Value) -> Checked {
    match markup.get("kind") {
        Some(kind) => ensure(
            kind == "plaintext" || includes(accepted, kind),
            "受け取れない形式の説明",
        ),
        None => Ok(()),
    }
}

fn check_item(item: &Value, completion: &Value) -> Checked {
    let support = &completion["completionItem"];
    let kinds = &completion["completionItemKind"]["valueSet"];
    // `valueSet` のない相手は、`Text` から `Reference` までしか知らない。
    ensure(
        kinds.is_array() || item["kind"].as_u64().is_none_or(|kind| kind <= 18),
        "相手の知らない kind",
    )?;
    ensure(
        item["insertTextFormat"] != 2 || support["snippetSupport"] == true,
        "スニペットを受け取れない",
    )?;
    ensure(
        item["textEdit"].get("insert").is_none() || support["insertReplaceSupport"] == true,
        "InsertReplaceEdit を受け取れない",
    )?;
    for (name, needed) in [
        ("commitCharacters", "commitCharactersSupport"),
        ("deprecated", "deprecatedSupport"),
        ("preselect", "preselectSupport"),
        ("tags", "tagSupport"),
        ("insertTextMode", "insertTextModeSupport"),
        ("labelDetails", "labelDetailsSupport"),
    ] {
        ensure(
            item.get(name).is_none() || is_supported(support, needed),
            &format!("相手が {needed} を宣言していない"),
        )?;
    }
    check_markup(&item["documentation"], &support["documentationFormat"])?;
    // 主な編集とも、互いにも重ならない。
    let mut edits: Vec<&Value> = list(&item["additionalTextEdits"]).collect();
    edits.extend(
        item.get("textEdit")
            .filter(|edit| edit.get("range").is_some()),
    );
    check_apart(&edits)?;
    let mut starts: Vec<_> = edits
        .iter()
        .map(|edit| position(&edit["range"]["start"]))
        .collect();
    starts.sort_unstable();
    ensure(
        starts.windows(2).all(|pair| pair[0] != pair[1]),
        "候補の編集が同じ位置から始まる",
    )
}

/// 置き換える範囲は 1 行で、尋ねた位置を含む。
fn check_replaced(item: &Value, asked: &Value) -> Checked {
    let edit = &item["textEdit"];
    for range in ["range", "insert", "replace"].map(|name| &edit[name]) {
        let (start, end, asked) = (
            position(&range["start"]),
            position(&range["end"]),
            position(asked),
        );
        ensure(
            range.is_null() || (start.0 == end.0 && start <= asked && asked <= end),
            "textEdit が 1 行でないか、尋ねた位置を含まない",
        )?;
    }
    Ok(())
}

/// 編集の範囲が重ならないか。同じ位置への挿入は重なりではない。
fn check_apart(edits: &[&Value]) -> Checked {
    let ends = |edit: &&Value| {
        let range = &edit["range"];
        (position(&range["start"]), position(&range["end"]))
    };
    let mut ranges: Vec<_> = edits.iter().map(ends).collect();
    ranges.sort_unstable();
    ensure(
        ranges.windows(2).all(|pair| pair[0].1 <= pair[1].0),
        "編集の範囲が重なっている",
    )
}
