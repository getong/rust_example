RETURN array::sort(
    ($start.{1..9+shortest=$target+ranks=1+inclusive+acyclic}(->follows->person))
        .map(|$path| $path.name)
);
