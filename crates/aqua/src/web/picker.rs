pub fn accepted<'a>(extensions: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let extensions: Vec<_> = extensions.into_iter().map(str::trim).collect();
    match extensions.contains(&"*") {
        true => Vec::new(),
        false => extensions
            .into_iter()
            .map(|extension| extension.trim_start_matches('.'))
            .filter(|extension| !extension.is_empty())
            .map(|extension| format!(".{}", extension.to_ascii_lowercase()))
            .fold(Vec::new(), |mut unique, extension| {
                if !unique.contains(&extension) {
                    unique.push(extension);
                }
                unique
            }),
    }
}

pub fn split_root(relative: &str) -> (&str, &str) {
    relative.split_once('/').unwrap_or(("", relative))
}
