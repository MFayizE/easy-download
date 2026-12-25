## ADDED Requirements

### Requirement: Placeholders of Date, Site and Category
The template of a rule SHALL also accept `{category}`, `{host}`, `{year}`, `{month}`, `{day}` and `{title}`. Each value MUST be cleaned like a file name before it is used, so that it cannot leave the target folder.

#### Scenario: Folder for each month
- **WHEN** a rule has the template `{category}/{year}-{month}/{title}.{ext}`
- **THEN** the file is saved in a folder for its category and the present month

#### Scenario: Hostile value
- **WHEN** a value contains `..`, a separator or a reserved device name
- **THEN** the file MUST stay below the target folder
