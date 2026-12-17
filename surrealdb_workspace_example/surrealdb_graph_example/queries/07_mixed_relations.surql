RETURN array::sort(array::distinct(
    $start
        ->follows->person
        ->follows->person
        ->follows->person
        ->follows->person
        ->follows->person
        ->follows->person
        ->follows->person
        ->works_at->company
        ->located_in->city.name
));
