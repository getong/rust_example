RETURN array::sort(array::distinct(
    $start->(follows WHERE since >= $min_year)->person->(follows WHERE since >= $min_year)->person.name
));
