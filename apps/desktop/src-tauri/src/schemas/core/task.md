---
type: schema
name: task
version: 1
properties:
  status:
    type: select
    options: [open, doing, done]
  assignee:
    type: relation
    target_type: person
  due:
    type: date
  priority:
    type: number
---
