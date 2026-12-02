---
type: schema
name: project
version: 1
properties:
  status:
    type: select
    options: [active, on hold, completed]
  owner:
    type: relation
    target_type: person
  start_date:
    type: date
  end_date:
    type: date
---
