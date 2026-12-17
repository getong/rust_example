RETURN array::sort(array::distinct(
    $start
        ->(follows WHERE since >= $min_year AND relationship = $relationship)->person
        ->(follows WHERE since >= $min_year AND relationship = $relationship)->person
        ->(follows WHERE since >= $min_year AND relationship = $relationship)->person
        ->(follows WHERE since >= $min_year AND relationship = $relationship)->person
        ->(follows WHERE since >= $min_year AND relationship = $relationship)->person
        ->(follows WHERE since >= $min_year AND relationship = $relationship)->person
        ->(follows WHERE since >= $min_year AND relationship = $relationship)->person
        ->(follows WHERE since >= $min_year AND relationship = $relationship)->person
        ->(follows WHERE since >= $min_year AND relationship = $relationship)->person.name
));
