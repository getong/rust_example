SELECT VALUE name
FROM array::distinct($start->follows->person->follows->person)
WHERE id != $start AND id NOT IN $start->follows->person
ORDER BY name;
