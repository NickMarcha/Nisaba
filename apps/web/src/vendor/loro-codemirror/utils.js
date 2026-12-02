/**
 * Get the text from the document
 */
export const defaultGetTextFromDoc = (doc) => {
    return doc.getText("codemirror");
};
